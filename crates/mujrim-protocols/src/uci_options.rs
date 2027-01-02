//! Parse advertised UCI options and map GUI resource knobs onto the names
//! each engine actually implements.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdvertisedUciOption {
    pub name: String,
    pub kind: UciOptionKind,
    pub min: Option<i64>,
    pub max: Option<i64>,
    /// What it is set to when the engine starts, if the engine says.
    pub default: Option<String>,
    /// What a combo can be set to.
    pub choices: Vec<String>,
}

/// What an engine cannot do as it was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unmet {
    /// It has no such option.
    Missing { name: String },
    /// Its option does not go that far.
    Limited { name: String, asked: i64, used: i64 },
    /// Its option does not know this choice and stays as it was.
    Unknown { name: String, value: String },
}

/// The options to send and what the engine cannot do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Routed {
    pub commands: Vec<(String, String)>,
    pub unmet: Vec<Unmet>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UciOptionKind {
    Check,
    Spin,
    Combo,
    Button,
    String,
}

const HASH_ALIASES: &[&str] = &["Hash", "HashSize", "TTSize", "Hash Table Size"];
const THREAD_ALIASES: &[&str] = &["Threads", "NumThreads", "Cores"];
const BOOK_ALIASES: &[&str] = &["OwnBook", "OwnBookUsage"];

pub fn parse_uci_option_line(line: &str) -> Option<AdvertisedUciOption> {
    let rest = line.strip_prefix("option name ")?;
    let (name, after_name) = rest.split_once(" type ")?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut tokens = after_name.split_whitespace();
    let kind = match tokens.next()? {
        "check" => UciOptionKind::Check,
        "spin" => UciOptionKind::Spin,
        "combo" => UciOptionKind::Combo,
        "button" => UciOptionKind::Button,
        "string" => UciOptionKind::String,
        _ => return None,
    };
    let choices = if kind == UciOptionKind::Combo {
        let listed = after_name.split(" var ").skip(1);
        listed.map(|choice| choice.trim().to_owned()).collect()
    } else {
        Vec::new()
    };
    // Its value can have spaces in it, so it ends where the next word of the protocol begins.
    let default = after_name.split_once("default ").map(|(_, rest)| {
        let end = [" min ", " max ", " var "]
            .iter()
            .filter_map(|word| rest.find(word))
            .min();
        rest[..end.unwrap_or(rest.len())].trim().to_owned()
    });
    let mut min = None;
    let mut max = None;
    while let Some(token) = tokens.next() {
        match token {
            "min" => min = tokens.next().and_then(|value| value.parse().ok()),
            "max" => max = tokens.next().and_then(|value| value.parse().ok()),
            _ => {}
        }
    }
    Some(AdvertisedUciOption {
        name: name.to_owned(),
        kind,
        min,
        max,
        default,
        choices,
    })
}

pub fn resolve_option_name<'a>(
    advertised: &'a [AdvertisedUciOption],
    aliases: &[&str],
) -> Option<&'a str> {
    aliases.iter().find_map(|alias| {
        advertised
            .iter()
            .find(|option| option.name.eq_ignore_ascii_case(alias))
            .map(|option| option.name.as_str())
    })
}

pub fn clamp_spin(advertised: &[AdvertisedUciOption], name: &str, value: i64) -> i64 {
    let Some(option) = advertised
        .iter()
        .find(|option| option.name.eq_ignore_ascii_case(name))
    else {
        return value;
    };
    let mut next = value;
    if let Some(min) = option.min {
        next = next.max(min);
    }
    if let Some(max) = option.max {
        next = next.min(max);
    }
    next
}

/// Fits what is asked for to the options an engine offers. Threads come before the table, which
/// some engines fill again when their number changes. An engine that advertised no options gets
/// the usual names.
pub fn route_options(
    advertised: &[AdvertisedUciOption],
    hash_mb: Option<usize>,
    threads: Option<usize>,
    own_book: Option<bool>,
    custom: &[(String, String)],
) -> Routed {
    let common = [
        (THREAD_ALIASES, threads.map(|threads| threads.to_string())),
        (HASH_ALIASES, hash_mb.map(|hash| hash.to_string())),
        (BOOK_ALIASES, own_book.map(|on| on.to_string())),
    ];
    let mut routed = Routed::default();
    for (aliases, value) in common {
        if let Some(value) = value {
            let offered = resolve_option_name(advertised, aliases);
            routed.add(advertised, offered.unwrap_or(aliases[0]), &value);
        }
    }
    for (name, value) in custom {
        routed.add(advertised, name, value);
    }
    routed
}

impl Routed {
    fn add(&mut self, advertised: &[AdvertisedUciOption], name: &str, value: &str) {
        if advertised.is_empty() {
            self.commands.push((name.to_owned(), value.to_owned()));
            return;
        }
        let offered = advertised
            .iter()
            .find(|option| option.name.eq_ignore_ascii_case(name));
        let Some(option) = offered else {
            let name = name.to_owned();
            self.unmet.push(Unmet::Missing { name });
            return;
        };
        let name = option.name.clone();
        let sent = match (option.kind, value.trim().parse::<i64>()) {
            (UciOptionKind::Spin, Ok(asked)) => {
                let used = clamp_spin(advertised, &name, asked);
                if used != asked {
                    let name = name.clone();
                    self.unmet.push(Unmet::Limited { name, asked, used });
                }
                used.to_string()
            }
            (UciOptionKind::Combo, _) if !option.choices.is_empty() => {
                let known = option
                    .choices
                    .iter()
                    .find(|choice| choice.eq_ignore_ascii_case(value.trim()));
                let Some(known) = known else {
                    let value = value.to_owned();
                    self.unmet.push(Unmet::Unknown { name, value });
                    return;
                };
                known.clone()
            }
            _ => value.to_owned(),
        };
        self.commands.push((name, sent));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_stockfish_hash_and_lc0_weights() {
        let hash =
            parse_uci_option_line("option name Hash type spin default 16 min 1 max 33554432")
                .expect("hash");
        assert_eq!(hash.name, "Hash");
        assert_eq!(hash.kind, UciOptionKind::Spin);
        assert_eq!(hash.min, Some(1));
        assert_eq!(hash.max, Some(33_554_432));
        let weights =
            parse_uci_option_line("option name WeightsFile type string default <autodiscover>")
                .expect("weights");
        assert_eq!(weights.name, "WeightsFile");
        assert_eq!(weights.kind, UciOptionKind::String);
        assert!(parse_uci_option_line("uciok").is_none());
        assert_eq!(hash.default.as_deref(), Some("16"));
        assert_eq!(weights.default.as_deref(), Some("<autodiscover>"));
    }

    #[test]
    fn a_default_value_can_have_spaces() {
        let line = "option name Style type combo default Very calm var Very calm var Wild";
        let style = parse_uci_option_line(line).expect("an option");
        assert_eq!(style.default.as_deref(), Some("Very calm"));
        assert_eq!(style.choices, ["Very calm", "Wild"]);
        let button = parse_uci_option_line("option name Clear Hash type button").unwrap();
        assert_eq!(button.default, None);
    }

    #[test]
    fn lc0_does_not_receive_hash_when_it_never_advertised_it() {
        let advertised = vec![
            parse_uci_option_line("option name Threads type spin default 2 min 1 max 128").unwrap(),
            parse_uci_option_line("option name WeightsFile type string default").unwrap(),
        ];
        let Routed { commands, unmet } = route_options(
            &advertised,
            Some(128),
            Some(4),
            Some(false),
            &[
                ("UseNNUE".to_owned(), "true".to_owned()),
                ("WeightsFile".to_owned(), "/nets/bt4.pb.gz".to_owned()),
            ],
        );
        assert!(
            commands
                .iter()
                .all(|(name, _)| !name.eq_ignore_ascii_case("Hash"))
        );
        assert_eq!(
            commands
                .iter()
                .find(|(name, _)| name == "Threads")
                .map(|(_, value)| value.as_str()),
            Some("4")
        );
        assert_eq!(
            commands
                .iter()
                .find(|(name, _)| name == "WeightsFile")
                .map(|(_, value)| value.as_str()),
            Some("/nets/bt4.pb.gz")
        );
        assert!(commands.iter().all(|(name, _)| name != "UseNNUE"));
        assert!(commands.iter().all(|(name, _)| name != "OwnBook"));
        let missing = ["Hash", "OwnBook", "UseNNUE"].map(|name| Unmet::Missing {
            name: name.to_owned(),
        });
        assert_eq!(unmet, missing);
    }

    #[test]
    fn hash_alias_and_spin_clamp() {
        let advertised = vec![
            parse_uci_option_line("option name HashSize type spin default 16 min 1 max 64")
                .unwrap(),
        ];
        let routed = route_options(&advertised, Some(512), None, None, &[]);
        assert_eq!(routed.commands, [("HashSize".to_owned(), "64".to_owned())]);
        let limited = Unmet::Limited {
            name: "HashSize".to_owned(),
            asked: 512,
            used: 64,
        };
        assert_eq!(routed.unmet, [limited]);
    }

    #[test]
    fn a_combo_gets_only_what_it_knows() {
        let line = "option name Personality type combo default Ateed var Ateed var Very Solid";
        let advertised = [parse_uci_option_line(line).expect("an option")];
        assert_eq!(advertised[0].choices, ["Ateed", "Very Solid"]);
        let ask = |value: &str| {
            let custom = [("personality".to_owned(), value.to_owned())];
            route_options(&advertised, None, None, None, &custom)
        };
        assert_eq!(
            ask("very solid").commands,
            [("Personality".to_owned(), "Very Solid".to_owned())]
        );
        let refused = ask("Wild");
        assert!(refused.commands.is_empty());
        assert_eq!(
            refused.unmet,
            [Unmet::Unknown {
                name: "Personality".to_owned(),
                value: "Wild".to_owned()
            }]
        );
    }

    #[test]
    fn empty_advertisement_keeps_legacy_hash_threads() {
        let routed = route_options(&[], Some(32), Some(2), Some(false), &[]);
        assert_eq!(
            routed.commands,
            [
                ("Threads".to_owned(), "2".to_owned()),
                ("Hash".to_owned(), "32".to_owned()),
                ("OwnBook".to_owned(), "false".to_owned()),
            ]
        );
    }
}
