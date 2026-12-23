//! Small helpers shared by the views. All the former sample data is gone: the
//! pages show what pusherd reports.

use crate::tokens;

/// (icon, hue) for a job or post state.
pub fn state_style(state: &str) -> (&'static str, u32) {
    match state {
        "ready" | "published" => ("circle-check", tokens::MINT),
        "rendering" => ("loader-circle", tokens::ACCENT),
        "queued" => ("clock", tokens::LILAC),
        "scheduled" => ("calendar", tokens::SKY_BLUE),
        "failed" => ("circle-x", tokens::ACCENT_STRONG),
        "draft" | "draft only" => ("pencil", tokens::PEACH),
        "sending" => ("send", tokens::ACCENT),
        _ => ("clock", 0xb59aa8),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_have_an_icon_and_a_hue() {
        assert_eq!(state_style("ready"), ("circle-check", tokens::MINT));
        assert_eq!(state_style("failed").0, "circle-x");
        assert_eq!(state_style("something else").0, "clock");
    }
}
