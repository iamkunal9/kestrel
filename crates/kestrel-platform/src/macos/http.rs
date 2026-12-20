//! Blocking HTTP over NSURLSession (system TLS, proxies; 0 B of TLS code, ADR-0021, ADR-0064).
//! Call from a background thread: `send` waits on the completion handler; `stream`
//! hands the body over piece by piece through a session delegate (ADR-0042).

use crate::PlatformError;
use crate::net::{HttpRequest, HttpResponse};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{AllocAnyThread, ClassType, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSData, NSError, NSObjectProtocol, NSString, NSURL};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

type Outcome = Result<(u16, Vec<u8>), String>;

pub fn send(
    req: &HttpRequest,
    progress: Option<&AtomicU64>,
    cancel: Option<&AtomicBool>,
) -> Result<HttpResponse, PlatformError> {
    let fail = |m: String| PlatformError(format!("http: {m}"));
    let url = NSURL::URLWithString(&NSString::from_str(&req.url))
        // The URL is not echoed: errors reach the log (ADR-0059).
        .ok_or_else(|| fail("invalid URL".into()))?;
    let (Some(req_cls), Some(session_cls), Some(config_cls)) = (
        AnyClass::get(c"NSMutableURLRequest"),
        AnyClass::get(c"NSURLSession"),
        AnyClass::get(c"NSURLSessionConfiguration"),
    ) else {
        return Err(fail("NSURLSession unavailable".into()));
    };
    let (tx, rx) = mpsc::channel::<Outcome>();
    // SAFETY: documented Foundation API on freshly created objects; the completion block
    // only copies data out and sends it through a channel.
    let (session, task): (Retained<AnyObject>, Retained<AnyObject>) = unsafe {
        let r: Retained<AnyObject> = msg_send![req_cls, requestWithURL: &*url];
        let _: () = msg_send![&*r, setHTTPMethod: &*NSString::from_str(req.method)];
        let _: () = msg_send![&*r, setTimeoutInterval: req.timeout.as_secs_f64()];
        for (k, v) in &req.headers {
            let _: () = msg_send![&*r, setValue: &*NSString::from_str(v),
                                  forHTTPHeaderField: &*NSString::from_str(k)];
        }
        if !req.body.is_empty() {
            let _: () = msg_send![&*r, setHTTPBody: &*NSData::with_bytes(&req.body)];
        }
        // Ephemeral, not the shared session: no cookies, URL cache or credential storage
        // persist the request (an API key, recorded audio) to disk (ADR-0059).
        let config: Retained<AnyObject> = msg_send![config_cls, ephemeralSessionConfiguration];
        let session: Retained<AnyObject> = if req.follow_redirects {
            msg_send![session_cls, sessionWithConfiguration: &*config]
        } else {
            // Task delegate methods such as redirection still reach the session
            // delegate when the task uses a completion handler. The session retains the
            // delegate until it is invalidated.
            let delegate: Retained<NoRedirectDelegate> =
                msg_send![NoRedirectDelegate::alloc(), init];
            let nil: *const AnyObject = std::ptr::null();
            msg_send![session_cls, sessionWithConfiguration: &*config,
                delegate: &*delegate, delegateQueue: nil]
        };
        let block = RcBlock::new(
            move |data: *mut NSData, resp: *mut AnyObject, error: *mut NSError| {
                let outcome = if let Some(e) = error.as_ref() {
                    Err(e.localizedDescription().to_string())
                } else {
                    let status: isize = match resp.as_ref() {
                        Some(r) if msg_send![r, isKindOfClass: NSHTTPURLResponse()] => {
                            msg_send![r, statusCode]
                        }
                        _ => 0,
                    };
                    let body = data.as_ref().map(|d| d.to_vec()).unwrap_or_default();
                    Ok((status as u16, body))
                };
                let _ = tx.send(outcome);
            },
        );
        let task: Retained<AnyObject> =
            msg_send![&*session, dataTaskWithRequest: &*r, completionHandler: &*block];
        (session, task)
    };
    // The session retains its delegate queue and tasks until invalidated; let the running
    // task finish (or be cancelled below), then free it.
    let _invalidate = Invalidate(session);
    // SAFETY: resume/cancel/countOfBytesReceived are plain NSURLSessionTask methods.
    unsafe {
        let _: () = msg_send![&*task, resume];
    }
    let deadline = Instant::now() + req.timeout + Duration::from_secs(5);
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok((status, body))) => return Ok(HttpResponse { status, body }),
            Ok(Err(e)) => return Err(fail(e)),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(fail("no response".into())),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Some(p) = progress {
            // SAFETY: int64_t property of a live task.
            let n: i64 = unsafe { msg_send![&*task, countOfBytesReceived] };
            p.store(n.max(0) as u64, Ordering::Relaxed);
        }
        let cancelled = cancel.is_some_and(|c| c.load(Ordering::Relaxed));
        if cancelled || Instant::now() > deadline {
            // SAFETY: cancelling a live task is always allowed.
            unsafe {
                let _: () = msg_send![&*task, cancel];
            }
            return Err(fail(
                if cancelled { "cancelled" } else { "timed out" }.into(),
            ));
        }
    }
}

/// Invalidates a per-request session when dropped (after the task was cancelled or ended).
struct Invalidate(Retained<AnyObject>);

impl Drop for Invalidate {
    fn drop(&mut self) {
        // SAFETY: finishTasksAndInvalidate is allowed on any live session, once or more.
        unsafe {
            let _: () = msg_send![&*self.0, finishTasksAndInvalidate];
        }
    }
}

#[allow(non_snake_case)]
fn NSHTTPURLResponse() -> &'static AnyClass {
    AnyClass::get(c"NSHTTPURLResponse").unwrap_or(NSData::class())
}

// ------------------------------------------------------------------ redirects (ADR-0070)

/// Answer `willPerformHTTPRedirection` with nil: the 3xx response is delivered as is and
/// no request (or header such as `Authorization`) is sent to the new location.
fn refuse_redirect(handler: &block2::DynBlock<dyn Fn(*mut AnyObject)>) {
    handler.call((std::ptr::null_mut(),));
}

define_class!(
    // SAFETY: NSObject subclass with no ivars and no overridden NSObject behaviour.
    #[unsafe(super = NSObject)]
    struct NoRedirectDelegate;

    unsafe impl NSObjectProtocol for NoRedirectDelegate {}

    impl NoRedirectDelegate {
        #[unsafe(method(URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:))]
        fn will_redirect(
            &self,
            _session: &AnyObject,
            _task: &AnyObject,
            _response: &AnyObject,
            _request: &AnyObject,
            handler: &block2::DynBlock<dyn Fn(*mut AnyObject)>,
        ) {
            refuse_redirect(handler);
        }
    }
);

// ------------------------------------------------------------------ streaming (ADR-0042)

enum StreamEvent {
    Data(u16, Vec<u8>),
    Done(u16, Option<String>),
}

struct StreamIvars {
    /// Bounded: a slow disk blocks the delegate queue (and so the socket) instead of
    /// buffering a whole model in RAM (ADR-0050).
    tx: mpsc::SyncSender<StreamEvent>,
    follow_redirects: bool,
}

/// Pieces in flight between the delegate queue and the reader (~16–64 KB each).
const STREAM_QUEUE: usize = 16;

fn task_status(task: &AnyObject) -> u16 {
    // SAFETY: `response` is a plain getter on NSURLSessionTask; statusCode only on the
    // HTTP subclass (checked).
    unsafe {
        let resp: *mut AnyObject = msg_send![task, response];
        match resp.as_ref() {
            Some(r) if msg_send![r, isKindOfClass: NSHTTPURLResponse()] => {
                let s: isize = msg_send![r, statusCode];
                s.clamp(0, u16::MAX as isize) as u16
            }
            _ => 0,
        }
    }
}

define_class!(
    // SAFETY: NSObject subclass with no overridden NSObject behaviour; ivars are Send+Sync.
    #[unsafe(super = NSObject)]
    #[ivars = StreamIvars]
    struct StreamDelegate;

    unsafe impl NSObjectProtocol for StreamDelegate {}

    impl StreamDelegate {
        #[unsafe(method(URLSession:dataTask:didReceiveData:))]
        fn did_receive_data(&self, _session: &AnyObject, task: &AnyObject, data: &NSData) {
            let _ = self
                .ivars()
                .tx
                .send(StreamEvent::Data(task_status(task), data.to_vec()));
        }

        #[unsafe(method(URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:))]
        fn will_redirect(
            &self,
            _session: &AnyObject,
            _task: &AnyObject,
            _response: &AnyObject,
            request: &AnyObject,
            handler: &block2::DynBlock<dyn Fn(*mut AnyObject)>,
        ) {
            if self.ivars().follow_redirects {
                handler.call((request as *const AnyObject as *mut AnyObject,));
            } else {
                refuse_redirect(handler);
            }
        }

        #[unsafe(method(URLSession:task:didCompleteWithError:))]
        fn did_complete(&self, _session: &AnyObject, task: &AnyObject, error: Option<&NSError>) {
            let err = error.map(|e| e.localizedDescription().to_string());
            let _ = self.ivars().tx.send(StreamEvent::Done(task_status(task), err));
        }
    }
);

/// Streaming GET/POST: `on_data(status, bytes)` receives the body piece by piece as it
/// arrives (return false to stop early). Fails only when nothing arrives for `idle`
/// (no total deadline), on a network error, or when `cancel` is set. Returns the status.
pub fn stream(
    req: &HttpRequest,
    idle: Duration,
    cancel: Option<&AtomicBool>,
    on_data: &mut dyn FnMut(u16, &[u8]) -> bool,
) -> Result<u16, PlatformError> {
    let fail = |m: String| PlatformError(format!("http: {m}"));
    let url = NSURL::URLWithString(&NSString::from_str(&req.url))
        // The URL is not echoed: errors reach the log (ADR-0059).
        .ok_or_else(|| fail("invalid URL".into()))?;
    let (Some(req_cls), Some(session_cls), Some(config_cls)) = (
        AnyClass::get(c"NSMutableURLRequest"),
        AnyClass::get(c"NSURLSession"),
        AnyClass::get(c"NSURLSessionConfiguration"),
    ) else {
        return Err(fail("NSURLSession unavailable".into()));
    };
    let (tx, rx) = mpsc::sync_channel::<StreamEvent>(STREAM_QUEUE);
    let delegate = StreamDelegate::alloc().set_ivars(StreamIvars {
        tx,
        follow_redirects: req.follow_redirects,
    });
    // SAFETY: plain NSObject init on a freshly allocated instance.
    let delegate: Retained<StreamDelegate> = unsafe { msg_send![super(delegate), init] };
    // SAFETY: documented Foundation API on freshly created objects. The session retains
    // the delegate until it is invalidated below; a nil queue gives a private serial one.
    let (session, _task): (Retained<AnyObject>, Retained<AnyObject>) = unsafe {
        let r: Retained<AnyObject> = msg_send![req_cls, requestWithURL: &*url];
        let _: () = msg_send![&*r, setHTTPMethod: &*NSString::from_str(req.method)];
        // NSURLRequest's timeout is an idle timeout (time between packets).
        let _: () = msg_send![&*r, setTimeoutInterval: idle.as_secs_f64()];
        for (k, v) in &req.headers {
            let _: () = msg_send![&*r, setValue: &*NSString::from_str(v),
                                  forHTTPHeaderField: &*NSString::from_str(k)];
        }
        if !req.body.is_empty() {
            let _: () = msg_send![&*r, setHTTPBody: &*NSData::with_bytes(&req.body)];
        }
        // Ephemeral: no NSURLCache, so a multi-hundred-MB model is not copied into the
        // URL cache next to the file we write (ADR-0050).
        let config: Retained<AnyObject> = msg_send![config_cls, ephemeralSessionConfiguration];
        let _: () = msg_send![&*config, setTimeoutIntervalForRequest: idle.as_secs_f64()];
        let nil: *const AnyObject = std::ptr::null();
        let session: Retained<AnyObject> = msg_send![session_cls,
            sessionWithConfiguration: &*config, delegate: &*delegate, delegateQueue: nil];
        let task: Retained<AnyObject> = msg_send![&*session, dataTaskWithRequest: &*r];
        let _: () = msg_send![&*task, resume];
        (session, task)
    };
    drop(delegate);
    let finish = |cancel_task: bool| {
        // SAFETY: invalidating releases the delegate; cancelling a live task is allowed.
        unsafe {
            if cancel_task {
                let _: () = msg_send![&*session, invalidateAndCancel];
            } else {
                let _: () = msg_send![&*session, finishTasksAndInvalidate];
            }
        }
    };
    let tick = Duration::from_millis(100).min(idle);
    let mut last = Instant::now();
    loop {
        match rx.recv_timeout(tick) {
            Ok(StreamEvent::Data(status, bytes)) => {
                last = Instant::now();
                if !on_data(status, &bytes) {
                    finish(true);
                    return Ok(status);
                }
            }
            Ok(StreamEvent::Done(status, None)) => {
                finish(false);
                return Ok(status);
            }
            Ok(StreamEvent::Done(_, Some(e))) => {
                finish(false);
                return Err(fail(e));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                finish(true);
                return Err(fail("no response".into()));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let cancelled = cancel.is_some_and(|c| c.load(Ordering::Relaxed));
        if cancelled || last.elapsed() > idle {
            finish(true);
            return Err(fail(if cancelled {
                "cancelled".into()
            } else {
                format!("no data for {} s", idle.as_secs())
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// Serves one canned response per connection; records each request's head.
    fn server(reply: impl Fn() -> String + Send + 'static) -> (u16, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for conn in l.incoming().flatten() {
                let mut conn = conn;
                let mut buf = [0u8; 8192];
                let n = conn.read(&mut buf).unwrap_or(0);
                log.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = conn.write_all(reply().as_bytes());
            }
        });
        (port, seen)
    }

    fn request(port: u16, follow_redirects: bool) -> HttpRequest {
        HttpRequest {
            method: "POST",
            url: format!("http://127.0.0.1:{port}/v1/audio/transcriptions"),
            headers: vec![("Authorization".into(), "Bearer secret-key".into())],
            body: b"audio".to_vec(),
            timeout: Duration::from_secs(10),
            follow_redirects,
        }
    }

    /// ADR-0070: a request that must not follow redirects gets the 3xx back, and the
    /// redirect target never sees it (nor its Authorization header).
    #[test]
    fn redirects_are_refused_unless_allowed() {
        let ok =
            || "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_owned();
        let (target, target_seen) = server(ok);
        let (origin, _) = server(move || {
            format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://localhost:{target}/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
        });

        let refused = send(&request(origin, false), None, None).unwrap();
        assert_eq!(refused.status, 307);
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            target_seen.lock().unwrap().is_empty(),
            "redirect target was contacted"
        );

        let followed = send(&request(origin, true), None, None).unwrap();
        assert_eq!(
            (followed.status, followed.body.as_slice()),
            (200, &b"ok"[..])
        );
        assert_eq!(target_seen.lock().unwrap().len(), 1);
    }
}
