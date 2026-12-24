use super::Core;
use std::collections::BTreeMap;

#[derive(Clone, Default, Debug)]
pub struct SubtitleStyle {
    pub text: String,
    pub background: String,
    pub outline: String,
    pub font: String,
    /// Black shadow opacity in percent and offset in pixels.
    pub shadow: Option<(u8, u8)>,
}

fn argb(value: &str) -> Option<&str> {
    let digits = value.strip_prefix('#')?;
    (digits.len() == 8 && digits.bytes().all(|c| c.is_ascii_hexdigit())).then_some(value)
}

impl SubtitleStyle {
    pub(super) fn apply(&self, options: &mut Vec<(&'static str, String)>) {
        for (key, color) in [
            ("sub-color", &self.text),
            ("sub-outline-color", &self.outline),
        ] {
            if let Some(value) = argb(color) {
                options.push((key, value.into()));
            }
        }
        let font = self.font.trim();
        if !font.is_empty() && !font.chars().any(char::is_control) {
            options.push(("sub-font", font.into()));
        }
        // libass uses BackColour for both effects. A box takes precedence.
        if let Some(value) = argb(&self.background).filter(|c| !c.starts_with("#00")) {
            options.push(("sub-border-style", "background-box".into()));
            options.push(("sub-back-color", value.into()));
            options.push(("sub-shadow-offset", "0".into()));
        } else if let Some((opacity, offset)) = self.shadow {
            let alpha = (u16::from(opacity.min(100)) * 255 + 50) / 100;
            options.push(("sub-border-style", "outline-and-shadow".into()));
            options.push(("sub-back-color", format!("#{alpha:02X}000000")));
            let distance = if alpha == 0 { 0 } else { offset.clamp(1, 8) };
            options.push(("sub-shadow-offset", distance.to_string()));
        } else if let Some(clear) = argb(&self.background) {
            options.push(("sub-border-style", "outline-and-shadow".into()));
            options.push(("sub-back-color", clear.into()));
            options.push(("sub-shadow-offset", "0".into()));
        }
    }
}

pub(super) fn observed(core: &Core) -> BTreeMap<String, String> {
    [
        "sub-color",
        "sub-outline-color",
        "sub-back-color",
        "sub-border-style",
        "sub-shadow-offset",
        "sub-outline-size",
        "sub-font",
        "sub-font-size",
        "sub-pos",
        "sub-bold",
        "sub-ass-override",
        "sub-filter-sdh",
    ]
    .into_iter()
    .filter_map(|key| core.get(key).map(|value| (key.to_string(), value)))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(style: SubtitleStyle) -> BTreeMap<&'static str, String> {
        let mut options = vec![];
        style.apply(&mut options);
        options.into_iter().collect()
    }
    #[test]
    fn invalid_overrides_leave_the_player_defaults_alone() {
        let invalid = SubtitleStyle {
            text: "red".into(),
            background: "#ABCDE".into(),
            outline: "#aaddzz01".into(),
            font: "bad\0font".into(),
            shadow: None,
        };
        assert!(read(invalid).is_empty());
        assert!(read(Default::default()).is_empty());
    }
    #[test]
    fn transparent_box_never_overrides_an_enabled_shadow() {
        let mut style = SubtitleStyle {
            background: "#00000000".into(),
            shadow: Some((50, 4)),
            ..Default::default()
        };
        let shadow = read(style.clone());
        assert_eq!(shadow["sub-border-style"], "outline-and-shadow");
        assert_eq!(shadow["sub-back-color"], "#80000000");
        assert_eq!(shadow["sub-shadow-offset"], "4");
        style.shadow = None;
        assert_eq!(read(style.clone())["sub-back-color"], "#00000000");
        style.background = "#AABBCCDD".into();
        style.shadow = Some((60, 5));
        let boxed = read(style);
        assert_eq!(boxed["sub-back-color"], "#AABBCCDD");
        assert_eq!(boxed["sub-shadow-offset"], "0");
        assert_eq!(boxed["sub-border-style"], "background-box");
    }
}
