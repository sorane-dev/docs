// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use super::Scenario;
use ibis_doc_model::{Fill, Media, MediaFormat, MediaId, Presentation, Slide};
use ibis_office_render::preload::set_pixel_budget;
use image::ImageEncoder as _;

pub(crate) fn deferred_picture_redraws_on_first_visit() {
    let mut presentation = Presentation::new();
    let second = presentation.new_slide_id();
    let media = MediaId(1);
    let mut slide = Slide::new(second);
    slide.background = Fill::Image(media);
    presentation.slides.push(slide);

    let pixels = image::RgbImage::from_pixel(4096, 3072, image::Rgb([214, 16, 30]));
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(pixels.as_raw(), pixels.width(), pixels.height(), image::ExtendedColorType::Rgb8)
        .unwrap();
    presentation.media.push(Media { id: media, format: MediaFormat::Png, data: png.into() });

    let mut scenario = Scenario::new_document(ibis_formats::Kind::Presentation);
    set_pixel_budget(0);
    scenario.update(|editor, window, cx| editor.load(presentation, "deferred-picture.pptx".into(), window, cx));
    set_pixel_budget(128 << 20);
    let preload = scenario.with(|editor, _| editor.resources.preload.clone());
    assert!(preload.finished());
    assert!(!scenario.with(|editor, _| preload.slide_ready(&editor.presentation().slides[1])));
    // Let the old one-shot picture watcher stop before navigating.
    scenario.advance_ms(100);

    scenario.update_without_settling(|editor, window, cx| editor.select_slide(second, window, cx));
    scenario.advance_ms(0);
    preload.wait_all();
    scenario.advance_ms(100);
    let (_, pixels) = scenario.picture();
    let red_pixels = pixels.chunks_exact(4).filter(|pixel| pixel[0] > 180 && pixel[1] < 50 && pixel[2] < 60).count();
    assert!(red_pixels > 1000, "decoded picture must appear without another slide change");
}
