/// Only the opening list is shown in the offline upgrade dialog.
pub fn extract(markdown: &str) -> String {
    markdown
        .trim_start_matches('\u{feff}')
        .trim_start()
        .lines()
        .map_while(|line| line.strip_prefix("- "))
        .map(|line| line.replace("**", "").replace('`', ""))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn instructions_stay_out_of_highlights_with_or_without_a_heading() {
    let notes = include_str!("../docs/releases/v1.2.0.md");
    let highlights = extract(notes);
    assert!(!highlights.is_empty());
    assert!(!highlights.contains("Download & Restart"));
    assert!(!highlights.contains("Update Now"));
    assert_eq!(extract(&notes.replace("## How to update", "")), highlights);
    assert_eq!(
        extract("- **First**\r\n- `Second`\r\n\r\n- Update"),
        "First\nSecond"
    );
}
