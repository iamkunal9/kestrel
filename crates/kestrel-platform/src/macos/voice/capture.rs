//! Microphone capture with cpal (CoreAudio AUHAL). The stream exists only while dictating,
//! so the orange mic indicator is off whenever Kestrel is idle.

use crate::PlatformError;
use crate::voice::{AudioFormat, AudioSink};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

pub struct AudioInput {
    _stream: cpal::Stream,
}

fn err(e: impl std::fmt::Display) -> PlatformError {
    PlatformError(format!("microphone: {e}"))
}

impl AudioInput {
    pub fn start(mut on_data: AudioSink) -> Result<(Self, AudioFormat), PlatformError> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or_else(|| err("no input device"))?;
        let supported = device.default_input_config().map_err(err)?;
        let config = supported.config();
        let format = AudioFormat {
            sample_rate: config.sample_rate,
            channels: config.channels,
        };
        let on_error = |e| log::warn!("microphone stream: {e}");
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream::<f32, _, _>(
                config,
                move |data, _| on_data(data, format),
                on_error,
                None,
            ),
            cpal::SampleFormat::I16 => {
                let mut scratch = Vec::new();
                device.build_input_stream::<i16, _, _>(
                    config,
                    move |data, _| {
                        scratch.clear();
                        scratch.extend(data.iter().map(|s| f32::from(*s) / 32768.0));
                        on_data(&scratch, format);
                    },
                    on_error,
                    None,
                )
            }
            other => return Err(err(format!("unsupported sample format {other:?}"))),
        }
        .map_err(err)?;
        stream.play().map_err(err)?;
        Ok((Self { _stream: stream }, format))
    }
}
