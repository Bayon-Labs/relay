//! The script the Owner writes: who the characters are and what they say.
//!
//! ```text
//! # A comment.
//! @dara = A young man, deep and calm voice
//! @sophy = A young woman, clear and bright voice
//!
//! dara (angry and upset tone): ហេតុអ្វីបានជាអ្នកកុហកខ្ញុំ?
//! sophy: ខ្ញុំសុំទោស។
//! ```

use std::fmt;
use std::path::PathBuf;

/// VoxPocket misreads long passages; past this many characters a line gets a
/// [`Warning`].
const LONG_LINE: usize = 200;

/// A character: a name and how they sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Character {
    pub name: String,
    /// The voice in English, such as "A young man, deep and calm voice".
    pub voice: String,
}

/// One thing a character says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub character: String,
    /// How it's said, in English, such as "angry and upset tone".
    pub style: Option<String>,
    /// Said the way this is, whoever's voice it's in.
    pub like: Option<Clip>,
    pub text: String,
}

/// A recording of someone speaking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub audio: PathBuf,
    /// The exact words said in it.
    pub words: String,
}

/// Something in a script that will be spoken, but maybe badly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// Where it is in the script, counted from 1.
    pub at: usize,
    pub message: String,
}

/// A mistake that stops a script from being spoken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError {
    /// Where it is in the script, counted from 1. `None` when it's about the
    /// whole script.
    pub at: Option<usize>,
    pub message: String,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.at {
            Some(at) => write!(f, "Line {at}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for ScriptError {}

/// A script that's ready to speak: every line's character is described.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    pub(crate) characters: Vec<Character>,
    pub(crate) lines: Vec<Line>,
    warnings: Vec<Warning>,
}

impl Script {
    pub fn parse(source: &str) -> Result<Self, ScriptError> {
        let mut characters: Vec<Character> = Vec::new();
        let mut lines: Vec<(usize, Line)> = Vec::new();
        let mut warnings = Vec::new();

        // Text saved on Windows can start with a byte order mark.
        let source = source.trim_start_matches('\u{feff}');
        for (index, raw) in source.lines().enumerate() {
            let at = index + 1;
            let error = |message: String| ScriptError {
                at: Some(at),
                message,
            };
            let raw = raw.trim();
            if raw.is_empty() || raw.starts_with('#') {
                continue;
            }
            if let Some(definition) = raw.strip_prefix('@') {
                let character = parse_character(definition).map_err(error)?;
                if characters.iter().any(|c| c.name == character.name) {
                    return Err(error(format!(
                        "\"{}\" is described twice. Keep one description.",
                        character.name
                    )));
                }
                characters.push(character);
                continue;
            }
            let line = parse_line(raw).map_err(error)?;
            let mut warn = |message: &str| {
                warnings.push(Warning {
                    at,
                    message: message.into(),
                })
            };
            if line.text.contains('ៗ') {
                warn("\"ៗ\" is often misread. Write the word twice instead.");
            }
            if line.text.chars().count() > LONG_LINE {
                warn("This line is long and may be misread. Split it into sentences.");
            }
            lines.push((at, line));
        }

        // Checked last, so characters can be described anywhere.
        for (at, line) in &lines {
            if !characters.iter().any(|c| c.name == line.character) {
                return Err(ScriptError {
                    at: Some(*at),
                    message: format!(
                        "Nobody is called \"{0}\". Describe their voice first: @{0} = A young woman, bright voice",
                        line.character
                    ),
                });
            }
        }
        if lines.is_empty() {
            return Err(ScriptError {
                at: None,
                message: "The script has no lines to speak.".into(),
            });
        }
        Ok(Self {
            characters,
            lines: lines.into_iter().map(|(_, line)| line).collect(),
            warnings,
        })
    }

    /// Has each line said like its recording, if there's one for it.
    pub fn like(mut self, clips: impl IntoIterator<Item = Option<Clip>>) -> Self {
        for (line, clip) in self.lines.iter_mut().zip(clips) {
            line.like = clip;
        }
        self
    }

    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    pub fn characters(&self) -> &[Character] {
        &self.characters
    }

    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }
}

fn parse_character(definition: &str) -> Result<Character, String> {
    let (name, voice) = definition.split_once('=').ok_or(
        "A character needs a name and a voice, such as: @dara = A young man, deep and calm voice",
    )?;
    let name = parse_name(name)?;
    let voice = voice.trim();
    if voice.is_empty() {
        return Err(format!("Describe how \"{name}\" sounds after the \"=\"."));
    }
    check_brackets(voice, "voice")?;
    Ok(Character {
        name,
        voice: voice.into(),
    })
}

fn parse_line(raw: &str) -> Result<Line, String> {
    // A style may hold a colon, so it's taken off before looking for the one
    // that starts the text.
    let start = raw.find([':', '(']);
    let (name, style, rest) = match start {
        Some(open) if raw[open..].starts_with('(') => {
            let (style, rest) = raw[open + 1..]
                .split_once(')')
                .ok_or("The style is missing its closing \")\".")?;
            (&raw[..open], Some(style.trim()), rest.trim_start())
        }
        Some(colon) => (&raw[..colon], None, &raw[colon..]),
        None => return Err(NOT_A_LINE.into()),
    };
    let text = rest.strip_prefix(':').ok_or(NOT_A_LINE)?.trim();
    let character = parse_name(name)?;
    if text.is_empty() {
        return Err(format!("\"{character}\" has nothing to say."));
    }
    // The model reads brackets at the start as a style, not as words.
    if text.starts_with('(') {
        return Err("Put the style before the colon, such as: dara (sad): ...".into());
    }
    let style = style.filter(|s| !s.is_empty());
    if let Some(style) = style {
        check_brackets(style, "style")?;
    }
    Ok(Line {
        character,
        style: style.map(Into::into),
        like: None,
        text: text.into(),
    })
}

const NOT_A_LINE: &str =
    "This isn't a spoken line. Write the character, a colon, then what they say, such as: dara: សួស្តី";

/// Names become file names, so they're limited to letters, digits, `-`, `_`.
/// Khmer vowel signs aren't letters to Unicode, so its whole block is allowed.
fn parse_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    let allowed = |c: char| {
        c.is_alphanumeric() || c == '-' || c == '_' || ('\u{1780}'..='\u{17ff}').contains(&c)
    };
    if name.is_empty() || !name.chars().all(allowed) {
        return Err(format!(
            "\"{name}\" can't be a character's name. Use letters, digits, - and _, with no spaces."
        ));
    }
    Ok(name.to_lowercase())
}

fn check_brackets(text: &str, what: &str) -> Result<(), String> {
    if text.contains(['(', ')']) {
        return Err(format!("A {what} can't have brackets in it."));
    }
    Ok(())
}
