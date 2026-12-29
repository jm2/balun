//! Explicit software deinterlacing for playsink's dynamically inserted filter.

use gst::prelude::*;
use gstreamer as gst;

use super::session::PlaybackSessionFailure;

const SETTINGS: [(&str, &str); 5] = [
    ("method", "yadif"),
    ("mode", "auto"),
    ("fields", "all"),
    ("tff", "auto"),
    ("locking", "none"),
];

fn configure(element: &gst::Element) -> Result<(), PlaybackSessionFailure> {
    for (property, nick) in SETTINGS {
        let spec = element
            .find_property(property)
            .ok_or(PlaybackSessionFailure::PipelineConstruction)?;
        let class = gst::glib::EnumClass::with_type(spec.value_type())
            .ok_or(PlaybackSessionFailure::PipelineConstruction)?;
        let value = class
            .to_value_by_nick(nick)
            .ok_or(PlaybackSessionFailure::PipelineConstruction)?;
        element.set_property(property, value);
        if enum_nick(element, property).as_deref() != Some(nick) {
            return Err(PlaybackSessionFailure::PipelineConstruction);
        }
    }
    Ok(())
}

fn enum_nick(element: &gst::Element, property: &str) -> Option<String> {
    element.find_property(property)?;
    let value = element.property_value(property);
    let (_, value) = gst::glib::EnumValue::from_value(&value)?;
    Some(value.nick().to_owned())
}

pub(super) fn install(pipeline: &gst::Pipeline) -> Result<(), PlaybackSessionFailure> {
    // Validate the installed implementation before a stream can be requested.
    // All methods used here are available at the GStreamer 1.20 floor.
    let probe = gst::ElementFactory::make("deinterlace")
        .build()
        .map_err(|_| PlaybackSessionFailure::PipelineConstruction)?;
    configure(&probe)?;
    pipeline.connect("element-setup", false, |args| {
        if let Some(element) = args
            .get(1)
            .and_then(|value| value.get::<gst::Element>().ok())
            && element
                .factory()
                .is_some_and(|factory| factory.name() == "deinterlace")
        {
            if configure(&element).is_err() {
                gst::element_error!(
                    element,
                    gst::CoreError::MissingPlugin,
                    ("The software deinterlacer does not support the required configuration")
                );
            } else {
                tracing::debug!(target: "balun::playback", method = "yadif",
                    fields = "all", mode = "auto", "configured software deinterlacing");
            }
        }
        None
    });
    Ok(())
}

fn framerate_label(rate: gst::Fraction) -> &'static str {
    // Negotiated caps are plugin-controlled. Keep useful standard frame-rate
    // categories without formatting arbitrary numerator/denominator values.
    match (rate.numer(), rate.denom()) {
        (24_000, 1_001) => "24000/1001",
        (24, 1) => "24/1",
        (25, 1) => "25/1",
        (30_000, 1_001) => "30000/1001",
        (30, 1) => "30/1",
        (48, 1) => "48/1",
        (50, 1) => "50/1",
        (60_000, 1_001) => "60000/1001",
        (60, 1) => "60/1",
        (100, 1) => "100/1",
        (120_000, 1_001) => "120000/1001",
        (120, 1) => "120/1",
        (200, 1) => "200/1",
        (240_000, 1_001) => "240000/1001",
        (240, 1) => "240/1",
        _ => "other",
    }
}

/// Whether hardware or software decodes the video, without plugin-controlled
/// names. A hardware decoder may not flag interlaced frames, which leaves them
/// combed even though the deinterlacer negotiates its full field rate.
pub(super) fn describe_decoder(pipeline: &gst::Element) -> &'static str {
    let Some(bin) = pipeline.downcast_ref::<gst::Bin>() else {
        return "none";
    };
    bin.iterate_recurse()
        .into_iter()
        .flatten()
        .filter_map(|element| {
            let factory = element.factory()?;
            let klass = factory.metadata(gst::ELEMENT_METADATA_KLASS)?;
            let has = |word| klass.split('/').any(|part| part == word);
            (has("Decoder") && has("Video")).then(|| {
                if has("Hardware") {
                    "hardware"
                } else {
                    "software"
                }
            })
        })
        .next()
        .unwrap_or("none")
}

/// Whether frames leave the filter progressive, and in which memory. In
/// `mode=auto` the filter passes interlaced caps it cannot map, such as a
/// hardware decoder's DMABuf, through unchanged: the output stays interlaced.
fn output_label(caps: &gst::CapsRef) -> (&'static str, &'static str) {
    let interlacing = match caps
        .structure(0)
        .and_then(|structure| structure.get::<&str>("interlace-mode").ok())
    {
        None | Some("progressive") => "progressive",
        Some("interleaved" | "mixed" | "fields" | "alternate") => "interlaced",
        Some(_) => "other",
    };
    // Caps without a memory feature, including meta-only features, are in
    // system memory.
    let memory = caps
        .features(0)
        .and_then(|features| {
            features
                .iter()
                .find(|feature| feature.as_str().starts_with("memory:"))
        })
        .map_or("system", |feature| match feature.as_str() {
            "memory:SystemMemory" => "system",
            "memory:DMABuf" => "dmabuf",
            "memory:VAMemory" => "va",
            "memory:GLMemory" => "gl",
            "memory:D3D11Memory" => "d3d11",
            "memory:D3D12Memory" => "d3d12",
            _ => "other",
        });
    (interlacing, memory)
}

/// Inspect the actual filter and its negotiated output, without arbitrary
/// caps text or element names entering diagnostics. The rate is what the caps
/// promise: frames not flagged as interlaced still pass through one for one.
pub(super) fn describe(pipeline: &gst::Element) -> String {
    let Some(bin) = pipeline.downcast_ref::<gst::Bin>() else {
        return "none".into();
    };
    let filters = bin
        .iterate_recurse()
        .into_iter()
        .flatten()
        .filter(|element| {
            element
                .factory()
                .is_some_and(|factory| factory.name() == "deinterlace")
        })
        .map(|element| {
            let method = if enum_nick(&element, "method").as_deref() == Some("yadif") {
                "yadif"
            } else {
                "other"
            };
            let caps = element.static_pad("src").and_then(|pad| pad.current_caps());
            let rate = caps
                .as_ref()
                .and_then(|caps| caps.structure(0)?.get::<gst::Fraction>("framerate").ok())
                .map_or("not negotiated", framerate_label);
            let (output, memory) = caps
                .as_ref()
                .map_or(("not negotiated", "not negotiated"), |caps| {
                    output_label(caps)
                });
            format!(
                "deinterlace method={method} negotiated-framerate={rate} \
                 output={output} memory={memory}"
            )
        })
        .collect::<Vec<_>>();
    if filters.is_empty() {
        "none".into()
    } else {
        filters.join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Observation {
        frames: Vec<Vec<u8>>,
        timings: Vec<(Option<gst::ClockTime>, Option<gst::ClockTime>)>,
        rate: Option<gst::Fraction>,
        interlace_mode: Option<String>,
    }

    fn render(width: i32, height: i32, mode: &str, method: &str) -> Observation {
        let stride = usize::try_from(width).unwrap();
        let rows = usize::try_from(height).unwrap();
        let inputs = (0..12)
            .map(|_| {
                let mut pixels = vec![128_u8; stride * rows * 3 / 2];
                for row in 0..rows {
                    pixels[row * stride..(row + 1) * stride].fill(if row % 4 < 2 {
                        32
                    } else {
                        224
                    });
                }
                let flags = if mode == "progressive" {
                    gst::BufferFlags::empty()
                } else {
                    interlaced_flags(true)
                };
                (pixels, flags)
            })
            .collect();
        render_inputs(width, height, mode, method, inputs)
    }

    fn interlaced_flags(top_first: bool) -> gst::BufferFlags {
        // GstVideoBufferFlags extend GstBufferFlags at FLAG_LAST:
        // INTERLACED = 1<<20 and TFF = 1<<21 (video-frame.h).
        gst::BufferFlags::from_bits_retain((1 << 20) | if top_first { 1 << 21 } else { 0 })
    }

    fn render_inputs(
        width: i32,
        height: i32,
        mode: &str,
        method: &str,
        inputs: Vec<(Vec<u8>, gst::BufferFlags)>,
    ) -> Observation {
        gst::init().unwrap();
        let pipeline = gst::Pipeline::new();
        let source = gst::ElementFactory::make("appsrc")
            .property("format", gst::Format::Time)
            .property("is-live", true)
            .build()
            .unwrap();
        let filter = gst::ElementFactory::make("deinterlace").build().unwrap();
        configure(&filter).unwrap();
        filter.set_property_from_str("method", method);
        let sink = gst::ElementFactory::make("fakesink")
            .property("sync", false)
            .property("signal-handoffs", true)
            .build()
            .unwrap();
        let caps = gst::Caps::builder("video/x-raw")
            .field("format", "I420")
            .field("width", width)
            .field("height", height)
            .field("framerate", gst::Fraction::new(30_000, 1_001))
            .field("interlace-mode", mode)
            .build();
        source.set_property("caps", &caps);
        pipeline.add_many([&source, &filter, &sink]).unwrap();
        gst::Element::link_many([&source, &filter, &sink]).unwrap();
        let output = Arc::new(Mutex::new(Observation::default()));
        let recorded = Arc::clone(&output);
        sink.connect("handoff", false, move |args| {
            let buffer = args[1].get::<gst::Buffer>().unwrap();
            let pad = args[2].get::<gst::Pad>().unwrap();
            let caps = pad.current_caps().unwrap();
            let caps = caps.structure(0).unwrap();
            let mut recorded = recorded.lock().unwrap();
            recorded.rate = caps.get("framerate").ok();
            recorded.interlace_mode = caps.get::<String>("interlace-mode").ok();
            recorded.timings.push((buffer.pts(), buffer.duration()));
            recorded
                .frames
                .push(buffer.map_readable().unwrap().to_vec());
            None
        });
        pipeline.set_state(gst::State::Playing).unwrap();
        for (index, (pixels, flags)) in inputs.into_iter().enumerate() {
            let index = u64::try_from(index).unwrap();
            let mut buffer = gst::Buffer::from_mut_slice(pixels);
            let data = buffer.get_mut().unwrap();
            data.set_pts(gst::ClockTime::from_nseconds(index * 1_001_000_000 / 30));
            data.set_duration(gst::ClockTime::from_nseconds(1_001_000_000 / 30));
            data.set_flags(flags);
            assert_eq!(
                source.emit_by_name::<gst::FlowReturn>("push-buffer", &[&buffer]),
                gst::FlowReturn::Ok
            );
        }
        assert_eq!(
            source.emit_by_name::<gst::FlowReturn>("end-of-stream", &[]),
            gst::FlowReturn::Ok
        );
        let terminal = pipeline.bus().unwrap().timed_pop_filtered(
            gst::ClockTime::from_seconds(10),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        );
        pipeline.set_state(gst::State::Null).unwrap();
        assert!(
            matches!(
                terminal.as_ref().map(|m| m.view()),
                Some(gst::MessageView::Eos(_))
            ),
            "{terminal:?}"
        );
        std::mem::take(&mut *output.lock().unwrap())
    }

    #[test]
    fn software_deinterlacing_preserves_static_detail_and_field_rate() {
        for (width, height, mode) in [(528, 480, "mixed"), (1920, 1080, "interleaved")] {
            // Two-line static detail is blurred by the old linear default.
            // Single-line alternating fields are ambiguous with field motion
            // and are deliberately not treated as a reconstruction oracle.
            let linear = render(width, height, mode, "linear");
            let output = render(width, height, mode, "yadif");
            assert_eq!(output.rate, Some(gst::Fraction::new(60_000, 1_001)));
            assert_eq!(output.interlace_mode.as_deref(), Some("progressive"));
            assert!(output.frames.len() >= 20);
            let frame = &output.frames[output.frames.len() / 2];
            let offset = usize::try_from(width * 20 + width / 2).unwrap();
            for row in 0..8 {
                assert_eq!(
                    frame[offset + row * usize::try_from(width).unwrap()],
                    if row % 4 < 2 { 32 } else { 224 }
                );
            }
            let baseline = &linear.frames[linear.frames.len() / 2];
            assert!(baseline[offset..offset + usize::try_from(width * 4).unwrap()].contains(&128));
        }
    }

    #[test]
    fn software_deinterlacing_leaves_progressive_frames_unchanged() {
        let output = render(1280, 720, "progressive", "yadif");
        assert_eq!(output.rate, Some(gst::Fraction::new(30_000, 1_001)));
        assert_eq!(output.frames.len(), 12);
        for frame in output.frames {
            for row in 0..720 {
                assert!(
                    frame[row * 1280..(row + 1) * 1280]
                        .iter()
                        .all(|pixel| *pixel == if row % 4 < 2 { 32 } else { 224 })
                );
            }
        }
    }

    #[test]
    fn mixed_caps_respect_progressive_buffer_flags() {
        let inputs: Vec<_> = (0..12_u8)
            .map(|index| {
                let mut pixels = vec![128; 528 * 480 * 3 / 2];
                for row in 0..480 {
                    pixels[row * 528..(row + 1) * 528].fill(if row % 2 == 0 {
                        32 + index
                    } else {
                        224 - index
                    });
                }
                (pixels, gst::BufferFlags::empty())
            })
            .collect();
        let output = render_inputs(528, 480, "mixed", "yadif", inputs.clone());
        assert_eq!(output.frames.len(), inputs.len());
        for (index, (frame, (expected, _))) in output.frames.iter().zip(&inputs).enumerate() {
            assert!(
                frame == expected,
                "progressive content changed at frame {index}"
            );
            assert_eq!(
                output.timings[index],
                (
                    Some(gst::ClockTime::from_nseconds(
                        u64::try_from(index).unwrap() * 1_001_000_000 / 30
                    )),
                    Some(gst::ClockTime::from_nseconds(1_001_000_000 / 30)),
                )
            );
        }
    }

    #[test]
    fn mixed_interlaced_fields_follow_top_and_bottom_first_flags() {
        for top_first in [true, false] {
            let inputs = (0..12_u8)
                .map(|index| {
                    let mut pixels = vec![128; 528 * 480 * 3 / 2];
                    for row in 0..480 {
                        let first = (row % 2 == 0) == top_first;
                        pixels[row * 528..(row + 1) * 528]
                            .fill(32 + index * 8 + if first { 0 } else { 4 });
                    }
                    (pixels, interlaced_flags(top_first))
                })
                .collect();
            let output = render_inputs(528, 480, "mixed", "yadif", inputs);
            let levels: Vec<_> = output
                .frames
                .iter()
                .map(|frame| frame[528 * 20 + 264])
                .collect();
            // YADIF synthesizes history at startup and drains it at EOS. This
            // checks the eight fully surrounded input frames, not those edges.
            assert_eq!(
                levels[4..20],
                (4..20_u8).map(|field| 32 + field * 4).collect::<Vec<_>>()
            );
            for field in 4..20_u64 {
                assert_eq!(
                    output.timings[usize::try_from(field).unwrap()],
                    (
                        Some(gst::ClockTime::from_nseconds(
                            (field / 2) * 1_001_000_000 / 30 + (field % 2) * (1_001_000_000 / 60)
                        )),
                        Some(gst::ClockTime::from_nseconds(1_001_000_000 / 60)),
                    ),
                    "incorrect timing for field {field}, top_first={top_first}"
                );
            }
        }
    }

    /// Frames for a cadence fixture: `None` is progressive, `Some(top_first)`
    /// interlaced. Input `i` has level `32 + 8i`; an interlaced input's later
    /// field is 4 brighter, so every field has its own level at row 20.
    fn cadence_inputs(layouts: &[Option<bool>]) -> Vec<(Vec<u8>, gst::BufferFlags)> {
        layouts
            .iter()
            .enumerate()
            .map(|(index, layout)| {
                let index = u8::try_from(index).unwrap();
                let mut pixels = vec![128; 528 * 480 * 3 / 2];
                for row in 0..480 {
                    let second = layout.is_some_and(|top_first| (row % 2 == 0) != top_first);
                    pixels[row * 528..(row + 1) * 528]
                        .fill(32 + index * 8 + if second { 4 } else { 0 });
                }
                (
                    pixels,
                    layout.map_or_else(gst::BufferFlags::empty, interlaced_flags),
                )
            })
            .collect()
    }

    /// Require one output per display interval: each progressive input once,
    /// with its own pixels and timing, and each interlaced input as its two
    /// fields in order at half-frame timing.
    fn assert_cadence(layouts: &[Option<bool>]) {
        let frame = 1_001_000_000 / 30;
        let field = 1_001_000_000 / 60;
        let inputs = cadence_inputs(layouts);
        let output = render_inputs(528, 480, "mixed", "yadif", inputs.clone());
        let levels: Vec<_> = output
            .frames
            .iter()
            .map(|frame| frame[528 * 20 + 264])
            .collect();
        eprintln!(
            "runtime={} levels={levels:?} timings={:?}",
            gst::version_string(),
            output.timings
        );
        let mut expected = Vec::new();
        for (index, layout) in layouts.iter().enumerate() {
            let start = u64::try_from(index).unwrap() * 1_001_000_000 / 30;
            let level = 32 + u8::try_from(index).unwrap() * 8;
            if layout.is_some() {
                expected.push((level, start, field));
                expected.push((level + 4, start + field, field));
            } else {
                expected.push((level, start, frame));
            }
        }
        let timings: Vec<_> = expected
            .iter()
            .map(|&(_, start, duration)| {
                (
                    Some(gst::ClockTime::from_nseconds(start)),
                    Some(gst::ClockTime::from_nseconds(duration)),
                )
            })
            .collect();
        assert_eq!(output.timings, timings, "one output per display interval");
        // Interpolated rows may differ slightly from the woven value; fields
        // are 4 levels apart, so 2 still identifies the field shown.
        for (index, (level, (expected, _, _))) in levels.iter().zip(&expected).enumerate() {
            assert!(
                level.abs_diff(*expected) <= 2,
                "output {index} shows level {level}, expected {expected}"
            );
        }
        for (index, layout) in layouts.iter().enumerate() {
            if layout.is_none() {
                let matching = output
                    .frames
                    .iter()
                    .filter(|frame| **frame == inputs[index].0)
                    .count();
                assert_eq!(matching, 1, "progressive frame {index} must pass once");
            }
        }
    }

    #[test]
    #[ignore = "V2.5/#78: upstream deinterlace bug at progressive/interlaced \
                transitions (GStreamer 1.28.2 to 1.28.7); see docs/deinterlace-evidence.md"]
    fn mixed_stream_switches_between_progressive_and_interlaced_buffers() {
        assert_cadence(&[
            None,
            None,
            Some(true),
            Some(true),
            None,
            None,
            Some(false),
            Some(false),
            None,
            None,
            None,
            None,
        ]);
    }

    #[test]
    #[ignore = "V2.5/#78: upstream deinterlace bug in the first and last fields of \
                an interlaced run (GStreamer 1.28.2 to 1.28.7); see docs/deinterlace-evidence.md"]
    fn interlaced_run_keeps_field_timing_at_start_and_end() {
        assert_cadence(&[Some(true); 12]);
    }

    fn describe_after_eos(caps: gst::Caps, flags: gst::BufferFlags) -> String {
        gst::init().unwrap();
        let pipeline = gst::Pipeline::new();
        let source = gst::ElementFactory::make("appsrc")
            .property("format", gst::Format::Time)
            .property("caps", &caps)
            .build()
            .unwrap();
        let filter = gst::ElementFactory::make("deinterlace").build().unwrap();
        configure(&filter).unwrap();
        let sink = gst::ElementFactory::make("fakesink")
            .property("sync", false)
            .build()
            .unwrap();
        pipeline.add_many([&source, &filter, &sink]).unwrap();
        gst::Element::link_many([&source, &filter, &sink]).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        for index in 0..6_u64 {
            let mut buffer = gst::Buffer::from_mut_slice(vec![128_u8; 64 * 48 * 3 / 2]);
            let data = buffer.get_mut().unwrap();
            data.set_pts(gst::ClockTime::from_nseconds(index * 1_001_000_000 / 30));
            data.set_duration(gst::ClockTime::from_nseconds(1_001_000_000 / 30));
            data.set_flags(flags);
            assert_eq!(
                source.emit_by_name::<gst::FlowReturn>("push-buffer", &[&buffer]),
                gst::FlowReturn::Ok
            );
        }
        assert_eq!(
            source.emit_by_name::<gst::FlowReturn>("end-of-stream", &[]),
            gst::FlowReturn::Ok
        );
        let terminal = pipeline.bus().unwrap().timed_pop_filtered(
            gst::ClockTime::from_seconds(10),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        );
        let report = describe(pipeline.upcast_ref());
        pipeline.set_state(gst::State::Null).unwrap();
        assert!(
            matches!(
                terminal.as_ref().map(|m| m.view()),
                Some(gst::MessageView::Eos(_))
            ),
            "{terminal:?}"
        );
        report
    }

    #[test]
    fn diagnostics_report_interlaced_frames_the_filter_passes_through() {
        gst::init().unwrap();
        let caps = |memory: Option<&str>, mode: &str| {
            let mut caps = gst::Caps::builder("video/x-raw")
                .field("format", "I420")
                .field("width", 64)
                .field("height", 48)
                .field("framerate", gst::Fraction::new(30_000, 1_001))
                .field("interlace-mode", mode)
                .build();
            if let Some(feature) = memory {
                caps.get_mut()
                    .unwrap()
                    .set_features(0, Some(gst::CapsFeatures::new([feature])));
            }
            caps
        };
        assert_eq!(
            describe_after_eos(caps(None, "mixed"), interlaced_flags(true)),
            "deinterlace method=yadif negotiated-framerate=60000/1001 \
             output=progressive memory=system"
        );
        assert_eq!(
            describe_after_eos(caps(None, "progressive"), gst::BufferFlags::empty()),
            "deinterlace method=yadif negotiated-framerate=30000/1001 \
             output=progressive memory=system"
        );
        // Software YADIF cannot map memory such as a hardware decoder's
        // DMABuf, so mode=auto forwards the interlaced frames unchanged.
        assert_eq!(
            describe_after_eos(caps(Some("memory:DMABuf"), "mixed"), interlaced_flags(true)),
            "deinterlace method=yadif negotiated-framerate=30000/1001 \
             output=interlaced memory=dmabuf"
        );
        for (memory, label) in [
            (Some("meta:GstVideoOverlayComposition"), "system"),
            (Some("memory:GLMemory"), "gl"),
            (Some("memory:VendorMemory"), "other"),
        ] {
            assert_eq!(
                output_label(&caps(memory, "interleaved")),
                ("interlaced", label)
            );
        }
        assert_eq!(output_label(&caps(None, "unknown")), ("other", "system"));
    }

    #[test]
    fn playsink_inserted_filters_receive_the_software_policy() {
        gst::init().unwrap();
        let playbin = gst::ElementFactory::make("playbin3")
            .build()
            .unwrap()
            .downcast::<gst::Pipeline>()
            .unwrap();
        install(&playbin).unwrap();
        let filter = gst::ElementFactory::make("deinterlace").build().unwrap();
        playbin.emit_by_name::<()>("element-setup", &[&filter]);
        assert_eq!(enum_nick(&filter, "method").as_deref(), Some("yadif"));
        assert_eq!(enum_nick(&filter, "mode").as_deref(), Some("auto"));
        assert_eq!(enum_nick(&filter, "fields").as_deref(), Some("all"));
        assert_eq!(enum_nick(&filter, "tff").as_deref(), Some("auto"));
    }
}
