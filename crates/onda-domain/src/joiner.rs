//! Fits a dictation to the text just before the caret (OUT-8..OUT-11), so
//! bursts of dictation read "Done. Next thing" rather than "Done.Next thing".

/// What the focused field holds, which decides how a dictation is fitted to
/// the text before the caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    /// Text the user writes. The dictation takes its case and its spacing
    /// from it.
    Prose,
    /// A terminal's screen. A prompt or a program's output comes before the
    /// caret and says nothing about sentences, so the dictation keeps its
    /// case and takes only its spacing.
    Terminal,
}

/// Returns `text` adjusted to follow `preceding`, the text before the caret
/// of a `field`.
///
/// - OUT-8: an empty `preceding` (start of field) or empty `text` returns
///   `text` unchanged.
/// - OUT-9: at a sentence start the first letter is uppercased.
/// - OUT-10: mid-sentence, a capitalized continuation word ("And", "The") is
///   lowercased.
/// - OUT-11: one leading space is inserted when the two sides would touch,
///   unless either side is in a script written without spaces.
///
/// OUT-9 and OUT-10 apply to [`FieldKind::Prose`] only.
pub fn join(text: &str, preceding: &str, field: FieldKind) -> String {
    crate::blood::join(text, preceding, field == FieldKind::Terminal)
}

/// Whether this character belongs to a script written without spaces.
pub fn is_written_without_spaces(c: char) -> bool {
    crate::blood::unspaced(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Case {
        name: &'static str,
        preceding: &'static str,
        text: &'static str,
        want: &'static str,
    }

    #[test]
    fn join_out_8_to_out_11() {
        let cases = [
            Case {
                name: "OUT-8 start of field",
                preceding: "",
                text: "hello there.",
                want: "hello there.",
            },
            Case {
                name: "OUT-8 empty text",
                preceding: "Done.",
                text: "",
                want: "",
            },
            Case {
                name: "OUT-9 after a sentence",
                preceding: "Done.",
                text: "Next thing.",
                want: " Next thing.",
            },
            Case {
                name: "OUT-9 after a sentence lowercased",
                preceding: "Done.",
                text: "next thing.",
                want: " Next thing.",
            },
            Case {
                name: "OUT-9 after a question",
                preceding: "Ready?",
                text: "yes.",
                want: " Yes.",
            },
            Case {
                name: "OUT-9 after an exclamation",
                preceding: "Cool cool cool!",
                text: "streets ahead.",
                want: " Streets ahead.",
            },
            Case {
                name: "OUT-9 after a space",
                preceding: "Done. ",
                text: "next thing.",
                want: "Next thing.",
            },
            Case {
                name: "OUT-9 after trailing tabs and spaces",
                preceding: "Done.\t ",
                text: "next thing.",
                want: "Next thing.",
            },
            Case {
                name: "OUT-9 after a no-break space",
                preceding: "Enroll at Greendale.\u{a0}",
                text: "and bring Troy.",
                want: "And bring Troy.",
            },
            Case {
                name: "OUT-10 mid-sentence before a no-break space",
                preceding: "Troy\u{a0}",
                text: "And Abed.",
                want: "and Abed.",
            },
            Case {
                name: "OUT-9 after a newline",
                preceding: "Dear Troy,\n",
                text: "thanks for",
                want: "Thanks for",
            },
            Case {
                name: "OUT-9 whitespace-only preceding is a sentence start",
                preceding: "   ",
                text: "troy",
                want: "Troy",
            },
            Case {
                name: "OUT-9 after a closing quote",
                preceding: "He said \"go.\"",
                text: "then left.",
                want: " Then left.",
            },
            Case {
                name: "OUT-9 after a closing curly quote and bracket",
                preceding: "(He said “go.”)",
                text: "then left.",
                want: " Then left.",
            },
            Case {
                name: "OUT-9 leading punctuation before the first letter",
                preceding: "Done.",
                text: "\"troy\" said",
                want: " \"Troy\" said",
            },
            Case {
                name: "OUT-10 mid-sentence continuation word",
                preceding: "I tried it",
                text: "And it worked.",
                want: " and it worked.",
            },
            Case {
                name: "OUT-10 mid-sentence other word",
                preceding: "I asked",
                text: "Troy Barnes.",
                want: " Troy Barnes.",
            },
            Case {
                name: "OUT-10 after a comma",
                preceding: "Well,",
                text: "The plan works.",
                want: " the plan works.",
            },
            Case {
                name: "OUT-10 contraction is not a continuation word",
                preceding: "Well",
                text: "It's fine.",
                want: " It's fine.",
            },
            Case {
                name: "OUT-10 word that only starts like one",
                preceding: "We met",
                text: "Andre.",
                want: " Andre.",
            },
            Case {
                name: "OUT-11 after an opening paren",
                preceding: "See (",
                text: "Greendale",
                want: "Greendale",
            },
            Case {
                name: "OUT-11 after an opening curly quote",
                preceding: "He said “",
                text: "Greendale",
                want: "Greendale",
            },
            Case {
                name: "OUT-11 before punctuation",
                preceding: "Troy",
                text: ", Abed",
                want: ", Abed",
            },
            Case {
                name: "OUT-11 Japanese takes no space",
                preceding: "こんにちは",
                text: "世界",
                want: "世界",
            },
            Case {
                name: "OUT-11 after Japanese punctuation",
                preceding: "行きます。",
                text: "ありがとう",
                want: "ありがとう",
            },
            Case {
                name: "OUT-11 Chinese takes no space",
                preceding: "你好",
                text: "世界",
                want: "世界",
            },
            Case {
                name: "OUT-11 Thai takes no space",
                preceding: "สวัสดี",
                text: "ครับ",
                want: "ครับ",
            },
            Case {
                name: "OUT-11 Latin after Japanese takes no space",
                preceding: "場所は",
                text: "Greendale",
                want: "Greendale",
            },
            Case {
                name: "OUT-11 Korean takes a space",
                preceding: "안녕하세요",
                text: "세계",
                want: " 세계",
            },
            Case {
                name: "OUT-11 text already starts with a space",
                preceding: "Troy",
                text: " and Abed",
                want: " and Abed",
            },
            Case {
                name: "leading digit does not capitalize later word",
                preceding: "Done.",
                text: "42 things happened.",
                want: " 42 things happened.",
            },
            Case {
                name: "leading currency does not capitalize later word",
                preceding: "Done.",
                text: "$50 for Troy.",
                want: " $50 for Troy.",
            },
            Case {
                name: "leading number before period does not lowercase next sentence",
                preceding: "Count to",
                text: "5. And then 6.",
                want: " 5. And then 6.",
            },
            Case {
                name: "all-caps acronym matching continuation word keeps case",
                preceding: "I live in",
                text: "OR and WA",
                want: " OR and WA",
            },
        ];
        for tc in cases {
            assert_eq!(
                join(tc.text, tc.preceding, FieldKind::Prose),
                tc.want,
                "{}",
                tc.name
            );
        }
    }

    #[test]
    fn a_terminal_gives_spacing_and_no_case() {
        let cases = [
            Case {
                name: "after a prompt",
                preceding: "troy@greendale:~$ ",
                text: "And so it begins.",
                want: "And so it begins.",
            },
            Case {
                name: "after a word",
                preceding: "troy@greendale:~$ echo enroll",
                text: "And so it begins.",
                want: " And so it begins.",
            },
            Case {
                name: "after a full stop",
                preceding: "troy@greendale:~$ echo done.",
                text: "next thing",
                want: " next thing",
            },
            Case {
                name: "after a space",
                preceding: "troy@greendale:~$ echo ",
                text: "The plan works",
                want: "The plan works",
            },
            Case {
                name: "an empty screen",
                preceding: "",
                text: "The plan works",
                want: "The plan works",
            },
        ];
        for tc in cases {
            assert_eq!(
                join(tc.text, tc.preceding, FieldKind::Terminal),
                tc.want,
                "{}",
                tc.name
            );
        }
    }
}
