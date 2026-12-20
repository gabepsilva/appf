use crate::output::term_safe_line;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum IconColor {
    Purple,
    Rose,
    Cyan,
    Yellow,
    Pink,
    Green,
    Lime,
    Indigo,
    Gray,
    Red,
    Blue,
    Orange,
}

impl IconColor {
    pub fn code(self) -> &'static str {
        match self {
            IconColor::Purple => "0xFFA34AFD",
            IconColor::Rose => "0xFFFB006D",
            IconColor::Cyan => "0xFF00C8FF",
            IconColor::Yellow => "0xFFFFBA00",
            IconColor::Pink => "0xFFF254BC",
            IconColor::Green => "0xFF2AC985",
            IconColor::Lime => "0xFFAAD93D",
            IconColor::Indigo => "0xFF535CE4",
            IconColor::Gray => "0xFF808080",
            IconColor::Red => "0xFFD2515F",
            IconColor::Blue => "0xFF409BF8",
            IconColor::Orange => "0xFFFF8933",
        }
    }

    pub const ALL: [IconColor; 12] = [
        IconColor::Purple,
        IconColor::Rose,
        IconColor::Cyan,
        IconColor::Yellow,
        IconColor::Pink,
        IconColor::Green,
        IconColor::Lime,
        IconColor::Indigo,
        IconColor::Gray,
        IconColor::Red,
        IconColor::Blue,
        IconColor::Orange,
    ];

    pub fn name(self) -> &'static str {
        match self {
            IconColor::Purple => "purple",
            IconColor::Rose => "rose",
            IconColor::Cyan => "cyan",
            IconColor::Yellow => "yellow",
            IconColor::Pink => "pink",
            IconColor::Green => "green",
            IconColor::Lime => "lime",
            IconColor::Indigo => "indigo",
            IconColor::Gray => "gray",
            IconColor::Red => "red",
            IconColor::Blue => "blue",
            IconColor::Orange => "orange",
        }
    }

    pub fn named_by_code(code: &str) -> Option<IconColor> {
        IconColor::ALL
            .into_iter()
            .find(|color| color.code().eq_ignore_ascii_case(code))
    }
}

pub fn icon_parts(name: &str) -> Result<(&str, &str)> {
    let is_part = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
    };
    match name.split_once('/') {
        Some((group, icon)) if is_part(group) && is_part(icon) => Ok((group, icon)),
        _ => Err(Error::Validation(format!(
            "'{}' is not an icon name. Give GROUP/NAME as the web app's Icon tab has it, \
             such as artificial_intelligence/ai-chip-spark.",
            term_safe_line(name)
        ))),
    }
}
