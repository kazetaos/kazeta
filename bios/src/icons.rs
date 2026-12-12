// The icons the bios offers for profiles: 32 by 32 pixel art in icons/, built into the bios. A profile
// given one of them gets a copy of its png, like it would get a copy of a game's icon.

pub struct BuiltinIcon {
    pub name: &'static str,
    pub png: &'static [u8],
}

/// The icon a new profile starts with, and the one shown for a profile without an icon
pub const GAMEPAD: usize = 0;

pub const ICONS: &[BuiltinIcon] = &[
    BuiltinIcon { name: "GAMEPAD", png: include_bytes!("../icons/gamepad.png") },
    BuiltinIcon { name: "SHIELD", png: include_bytes!("../icons/shield.png") },
    BuiltinIcon { name: "POTION", png: include_bytes!("../icons/potion.png") },
    BuiltinIcon { name: "HEART", png: include_bytes!("../icons/heart.png") },
    BuiltinIcon { name: "TROPHY", png: include_bytes!("../icons/trophy.png") },
    BuiltinIcon { name: "GEM", png: include_bytes!("../icons/gem.png") },
    BuiltinIcon { name: "CROWN", png: include_bytes!("../icons/crown.png") },
    BuiltinIcon { name: "COIN", png: include_bytes!("../icons/coin.png") },
    BuiltinIcon { name: "KEY", png: include_bytes!("../icons/key.png") },
    BuiltinIcon { name: "ROCKET", png: include_bytes!("../icons/rocket.png") },
    BuiltinIcon { name: "NOTE", png: include_bytes!("../icons/note.png") },
    BuiltinIcon { name: "SLIME", png: include_bytes!("../icons/slime.png") },
    BuiltinIcon { name: "HANDHELD", png: include_bytes!("../icons/handheld.png") },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_pngs_with_unique_names() {
        for (i, icon) in ICONS.iter().enumerate() {
            assert!(icon.png.starts_with(b"\x89PNG"), "{}", icon.name);
            assert_eq!(ICONS.iter().position(|other| other.name == icon.name), Some(i));
        }
    }

    #[test]
    fn gamepad_is_the_gamepad() {
        assert_eq!(ICONS[GAMEPAD].name, "GAMEPAD");
    }
}
