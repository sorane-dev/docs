// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Regression tests for `cached_paint` interactions in slideshow mode:
//! 1. `slide_offscreen` (used during transitions) must not skip child layout/paint when a shape is already cached via `cached_paint`.
//! 2. Text remains visible on slideshow start and during offscreen transitions.

use crate::ext::*;
use crate::shell::scenario::Scenario;
use ibis_doc_model::{Animation, AnimationClass, AnimationLook, AnimationSide, AnimationStart, Color, Command, EmuRect, Fill, Rgb, Shape, ShapeId, TextStyle, Transition};

pub(crate) fn all() -> Vec<(&'static str, fn())> {
    vec![
        ("pptx::slideshow_anim_stress_test_keeps_text_across_start_and_transition", keeps_text_across_start_and_transition),
    ]
}

fn count_bright_pixels(img: &image::RgbaImage, x0_frac: f32, x1_frac: f32, y0_frac: f32, y1_frac: f32) -> usize {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let x0 = (w * x0_frac) as u32;
    let x1 = (w * x1_frac) as u32;
    let y0 = (h * y0_frac) as u32;
    let y1 = (h * y1_frac) as u32;
    let mut count = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = img.get_pixel(x, y);
            if p[0] > 180 && p[1] > 180 && p[2] > 180 {
                count += 1;
            }
        }
    }
    count
}

fn keeps_text_across_start_and_transition() {
    let mut s = Scenario::new_document(ibis_formats::Kind::Presentation);
    s.size(960., 540.);
    if s.with(|e, _| e.presentation().slides.len() < 2) {
        s.update(|e, w, cx| e.add_slide(w, cx));
        s.settle();
    }
    let (first, second) = s.with(|e, _| (e.presentation().slides[0].id, e.presentation().slides[1].id));
    let (shape0, shape1) = (ShapeId(10_001), ShapeId(10_002));
    let tb0 = Shape::text_box(shape0, EmuRect::new(731_520, 1_500_000, 10_000_000, 1_200_000), "Slideshow Title Text");
    let tb1 = Shape::text_box(shape1, EmuRect::new(731_520, 3_600_000, 10_000_000, 1_000_000), "Slideshow Subtitle Text");

    let dark_bg = Fill::Solid(Color::opaque(Rgb::from_rgb(15, 18, 38)));
    let white_style = TextStyle {
        color: Rgb::from_rgb(255, 255, 255),
        font_size: 4000,
        ..Default::default()
    };
    let mut entrance = Animation::effect(shape0, AnimationClass::Entrance, AnimationLook::Fly(AnimationSide::Left));
    entrance.start = AnimationStart::WithPrevious;
    entrance.duration = 500;

    s.update(|e, _, cx| {
        e.run(
            vec![
                Command::SetBackground { slide: first, fill: dark_bg.clone() },
                Command::InsertShape { slide: first, shapes: vec![(0, tb0), (1, tb1)] },
                Command::SetTextStyle { slide: first, shape: shape0, style: white_style.clone() },
                Command::SetTextStyle { slide: first, shape: shape1, style: white_style },
                Command::SetAnimations { slide: first, animations: vec![entrance] },
                Command::SetBackground { slide: second, fill: dark_bg },
                Command::SetTransition { slide: second, transition: Some(Transition { duration: 2000, ..Transition::new("fade") }) },
            ],
            cx,
        )
    });
    s.page(0);
    s.update(|e, w, cx| e.start_slideshow(w, cx));
    let step_after_start = s.with(|e, _| e.slideshow().unwrap().step);
    let anims_len = s.with(|e, _| e.presentation().slides[0].animations.len());
    s.update(|e, _, cx| {
        if let Some(show) = e.slideshow_mut() {
            show.anim_at = Some(1000.0);
        }
        cx.notify();
    });
    s.settle();

    // Slide 1: both animated title and static subtitle must render bright text over #0F1226.
    let start_shot = s.screenshot("slideshow-cached-paint-slide1-start");
    let start_img = image::open(start_shot).unwrap().to_rgba8();
    let title_pixels = count_bright_pixels(&start_img, 0.05, 0.95, 0.15, 0.55);
    let subtitle_pixels = count_bright_pixels(&start_img, 0.05, 0.95, 0.50, 0.85);
    assert!(title_pixels > 50, "slide 1 title text missing on slideshow start (bright pixels: {title_pixels}, step={step_after_start}, anims={anims_len})");
    assert!(subtitle_pixels > 50, "slide 1 subtitle text missing on slideshow start (bright pixels: {subtitle_pixels})");

    // Step to slide 2 and hold mid-transition (100 ms into 2000 ms "push" so slide 1 is drawn via `slide_offscreen`).
    // Previously, shapes cached on slide 1 would disappear inside `Offscreen` because `CachedPaint::request_layout`
    // saw `in_offscreen() == false` while `CachedPaint::paint` saw `in_offscreen() == true`.
    s.update(|e, _, _| {
        if let Some(show) = e.slideshow_mut() {
            show.transition_at = Some(100.0);
        }
    });
    s.key("space");
    s.settle();

    let trans_shot = s.screenshot("slideshow-cached-paint-slide1-to-2-transition");
    let trans_img = image::open(trans_shot).unwrap().to_rgba8();
    let trans_pixels = count_bright_pixels(&trans_img, 0.05, 0.95, 0.15, 0.85);
    assert!(trans_pixels > 50, "slide 1 text disappeared during offscreen transition (bright pixels: {trans_pixels})");

    s.update(|e, w, cx| e.end_slideshow(w, cx));
}
