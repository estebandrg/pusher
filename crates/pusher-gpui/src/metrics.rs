use super::*;
use serde_json::Value;

pub fn numbers(row: &Value) -> Div {
    let text = if row["views"].is_number() {
        format!("{} views   ·   {} likes   ·   {} comments   ·   {} shares",
            row["views"], row["likes"], row["comments"], row["shares"])
    } else {
        "Not measured yet".into()
    };
    div().text_size(px(12.)).text_color(muted(0.78)).child(text)
}
