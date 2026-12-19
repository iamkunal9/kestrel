//! Blocking HTTP over NSURLSession (system TLS, proxies; 0 B of TLS code, ADR-0021).
//! Call from a background thread: it waits on the completion handler.

use crate::PlatformError;
use crate::voice::{HttpRequest, HttpResponse};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{ClassType, msg_send};
use objc2_foundation::{NSData, NSError, NSString, NSURL};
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
        .ok_or_else(|| fail(format!("bad URL {}", req.url)))?;
    let (Some(req_cls), Some(session_cls)) = (
        AnyClass::get(c"NSMutableURLRequest"),
        AnyClass::get(c"NSURLSession"),
    ) else {
        return Err(fail("NSURLSession unavailable".into()));
    };
    let (tx, rx) = mpsc::channel::<Outcome>();
    // SAFETY: documented Foundation API on freshly created objects; the completion block
    // only copies data out and sends it through a channel.
    let task: Retained<AnyObject> = unsafe {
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
        let session: Retained<AnyObject> = msg_send![session_cls, sharedSession];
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
        msg_send![&*session, dataTaskWithRequest: &*r, completionHandler: &*block]
    };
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

#[allow(non_snake_case)]
fn NSHTTPURLResponse() -> &'static AnyClass {
    AnyClass::get(c"NSHTTPURLResponse").unwrap_or(NSData::class())
}
