use super::*;

#[test]
fn deep_link_opens_a_confirmation_in_the_browser_before_persisting_or_fetching() {
    let uri = std::ffi::OsString::from("nvforever://add-source?github=Community/CodeMods");
    let handoff = cli_source(["--add-source".into(), uri]).unwrap();
    let mut browser = Browser::from_cli(handoff);
    let ctx = egui::Context::default();
    let home = EngineHome::new(
        std::env::temp_dir().join(format!("nvf-codemod-ui-{}", uuid::Uuid::new_v4())),
    );
    let mut painted = Vec::new();
    for n in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 560.0),
            )),
            time: Some(f64::from(n) * 0.1),
            focused: true,
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| browser.page(ui, Some(&home), ""));
        for shape in &out.shapes {
            collect_words(&shape.shape, &mut painted);
        }
        out.drop_without_applying_deltas();
    }
    assert!(painted
        .iter()
        .any(|text| text == "Third-Party Source (Community/CodeMods)"));
    assert!(painted.iter().any(|text| text == "Add this source"));
    assert!(painted.iter().any(|text| text == "Cancel"));
    assert!(browser.refresh.is_none());
    assert!(!home.root.exists());
}

fn collect_words(shape: &egui::Shape, words: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(text) => words.push(text.galley.text().to_owned()),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect_words(shape, words)),
        _ => {}
    }
}
