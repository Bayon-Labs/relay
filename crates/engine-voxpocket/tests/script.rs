//! The script format.

use vidpipe_engine_voxpocket::{Script, ScriptError};

fn error(source: &str) -> ScriptError {
    Script::parse(source).unwrap_err()
}

#[test]
fn reads_characters_styles_and_lines() {
    let script = Script::parse(
        "\u{feff}# A comment\n@Dara = A young man, deep voice\n\n\
         dara (angry: very) : ហេតុអ្វី? ម៉ោង 3:30\nDARA: ទេ (អត់ទេ)\n",
    )
    .unwrap();

    assert_eq!(script.characters()[0].name, "dara");
    assert_eq!(script.characters()[0].voice, "A young man, deep voice");
    let [first, second] = script.lines() else {
        panic!("two lines")
    };
    assert_eq!(first.style.as_deref(), Some("angry: very"));
    assert_eq!(first.text, "ហេតុអ្វី? ម៉ោង 3:30");
    assert_eq!((second.character.as_str(), &second.style), ("dara", &None));
    assert_eq!(second.text, "ទេ (អត់ទេ)");
    assert!(script.warnings().is_empty());
}

#[test]
fn characters_can_have_khmer_names_and_be_described_later() {
    let script = Script::parse("សុភា: សួស្តី\n@សុភា = A young woman").unwrap();
    assert_eq!(script.lines()[0].character, "សុភា");
}

#[test]
fn mistakes_name_their_line() {
    for (source, at) in [
        ("@dara = A man\n\nសួស្តី", 3),
        ("@dara = A man\nsophy: សួស្តី", 2),
        ("@dara = A man\n@dara = A boy", 2),
        ("@dara", 1),
        ("@dara =", 1),
        ("@da ra = A man", 1),
        ("@../dara = A man", 1),
        ("@dara = A man (old)", 1),
        ("@dara = A man\ndara:", 2),
        ("@dara = A man\ndara (sad: សួស្តី", 2),
        ("@dara = A man\ndara (sad) សួស្តី", 2),
        ("@dara = A man\ndara: (sad) សួស្តី", 2),
    ] {
        assert_eq!(error(source).at, Some(at), "{source}");
    }
    assert_eq!(error("@dara = A man").at, None);
}

#[test]
fn warns_about_what_the_model_misreads() {
    let long = "ក".repeat(201);
    let script = Script::parse(&format!("@a = A man\na: ភ្លាមៗ\na: {long}")).unwrap();
    let at: Vec<usize> = script.warnings().iter().map(|w| w.at).collect();
    assert_eq!(at, [2, 3]);
}

#[test]
fn the_example_scene_is_valid() {
    let script = Script::parse(include_str!("../examples/scene.txt")).unwrap();
    assert_eq!(script.lines().len(), 4);
    assert!(script.warnings().is_empty());
}
