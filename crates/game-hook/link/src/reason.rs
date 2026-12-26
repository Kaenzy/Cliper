//! Why a game cannot be recorded this way, in words the settings can show.

macro_rules! reasons {
    ($($name:ident = $code:literal, $text:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u32)]
        pub enum Reason { $($name = $code),* }

        impl Reason {
            pub fn from_code(code: u32) -> Option<Reason> {
                match code { $($code => Some(Reason::$name),)* _ => None }
            }

            pub fn text(self) -> &'static str {
                match self { $(Reason::$name => $text),* }
            }
        }
    };
}

reasons! {
    NotIncluded = 1, "This game is not on your list";
    AntiCheat = 2, "Files of an anti-cheat were found next to this game. Confirm it in the settings first";
    NotAllowed = 3, "Windows does not allow it. The game may be running as administrator";
    ThirtyTwoBit = 4, "This is a 32-bit game";
    NoAnswer = 5, "The game did not answer";
    NoFile = 6, "The file for direct recording is missing or was blocked";
    OldVersion = 7, "The game has to be restarted after the Cliper update";
    Busy = 8, "Another recorder is already using it";
    NotOpenGl = 9, "This game does not draw with OpenGL, and only that is possible so far";
    OldOpenGl = 10, "The graphics driver only offers an old OpenGL";
    NoInterop = 11, "The graphics driver cannot share OpenGL pictures";
    UnknownChip = 12, "The graphics chip of the game could not be identified";
    NoDevice = 13, "The shared pictures could not be created";
    GlError = 14, "The graphics driver refused to copy the picture";
    DeviceLost = 15, "The graphics driver restarted";
    Broken = 16, "Direct recording stopped after an internal error";
    OtherChip = 17, "Cliper has to be restarted once to record on the graphics chip of this game";
    NoEncoder = 18, "The graphics chip of this game cannot record video";
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.text())
    }
}

impl std::error::Error for Reason {}
