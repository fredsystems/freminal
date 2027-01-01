//! Every committed seed, by name, with what is found in it and what becomes of
//! it. A seed that stops reaching what its name says fails here, and so does a
//! seed without a line in the table.

use freminal_terminal_emulator::hints::{HintPresence, HintTarget, find_hints, presences};

use crate::corpus_files;
use crate::hint_targets::input::decode;
use crate::hint_targets::session::{Session, snapshots};
use crate::work::Counting;

/// `items`, with each run of equal ones written once with its length.
fn runs(items: impl Iterator<Item = String>) -> String {
    let mut runs: Vec<(String, usize)> = Vec::new();
    for item in items {
        match runs.last_mut() {
            Some((last, count)) if *last == item => *count += 1,
            _ => runs.push((item, 1)),
        }
    }
    runs.into_iter()
        .map(|(item, count)| {
            if count == 1 {
                item
            } else {
                format!("{item} x{count}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A target's kind, text (long text as its length) and the rows it is on.
fn named(target: &HintTarget) -> String {
    let kind = format!("{:?}", target.kind)
        .replace("Detected(", "")
        .replace(')', "");
    let text = if target.shown.len() > 48 {
        format!("<{} bytes>", target.shown.len())
    } else {
        target.shown.clone()
    };
    match target.cells.len() {
        1 => format!("{kind} {text}"),
        rows => format!("{kind} {text} on {rows} rows"),
    }
}

/// One line for each step: what is found on it, then, once something has been
/// found, what became of the targets found first.
fn story(data: &[u8]) -> Vec<String> {
    let plan = decode(data).unwrap();
    let mut held: Option<Vec<HintTarget>> = None;
    let mut story = Vec::new();
    let done: Result<(), ()> = snapshots(&plan, |_, snapshot| {
        let found = find_hints(snapshot);
        let mut line = format!(
            "{:?}: {}",
            found.search,
            runs(found.targets.iter().map(named))
        );
        if let Some(held) = &held {
            let answers = presences(held, snapshot);
            line.push_str(" | ");
            line.push_str(&runs(
                answers.iter().map(|a: &HintPresence| format!("{a:?}")),
            ));
        } else if !found.targets.is_empty() {
            held = Some(found.targets);
        }
        story.push(line);
        Ok(())
    });
    done.unwrap();
    story
}

const STORIES: &[(&str, &[&str])] = &[
    (
        "alternate-screen",
        &[
            "Complete: Number 1111",
            "Complete: Number 2222 | Gone",
            "Complete: Number 1111 | Shown",
        ],
    ),
    ("alternate-screen-entered-over-and-over", &["Complete: "]),
    (
        "block-lost-what-followed-the-target",
        &[
            "Incomplete: Ipv4 10.0.0.1",
            "Complete: Ipv4 10.0.0.1 | Gone",
        ],
    ),
    (
        "block-now-ends-past-the-target",
        &["Complete: Number 1234", "Complete: Number 1234 | Gone"],
    ),
    (
        "block-now-starts-before-the-target",
        &["Complete: Number 1234", "Complete:  | Gone"],
    ),
    ("cut-off-at-the-bottom", &["Complete: Number 5678"]),
    ("cut-off-at-the-top", &["Complete: Number 5678"]),
    (
        "double-width-row",
        &["Complete: Number 1234, Ipv4 10.0.0.1"],
    ),
    (
        "extra-fold-rows",
        &[
            "Complete: ",
            "Complete: Number 1234",
            "Complete: Number 1234 | Shown",
        ],
    ),
    (
        "hash",
        &["Complete: Hash abc1234, Hash 3f786850e387550fdab836ed7e6dc881de23001b"],
    ),
    ("ipv4", &["Complete: Ipv4 10.0.0.1, Ipv4 192.168.100.200"]),
    (
        "ipv6",
        &[
            "Complete: Ipv6 fe80::1, Ipv6 fe80::1%eth0, Ipv6 2001:db8::8a2e:370:7334, Ipv6 ::ffff:10.1.2.3",
        ],
    ),
    ("line-over-the-limit", &["Incomplete: Number 2222"]),
    (
        "link-and-number-on-one-line",
        &["Complete: Link docs, Number 1234"],
    ),
    (
        "link-over-its-own-address",
        &["Complete: Link http://a.b/ppppppppppppppppppppA on 4 rows"],
    ),
    (
        "link-over-wrapped-blocks",
        &["Complete: Link aba, Link bab, Link ab"],
    ),
    ("link-padded-with-blanks", &["Complete: Link see docs"]),
    ("link-sent-for-every-cell", &["Complete: Link xxxxxxxx"]),
    ("linked-address-cut-at-the-top", &["Complete: "]),
    (
        "long-url-stays-shown",
        &[
            "Complete: Link <4108 bytes> on 52 rows",
            "Complete: Link <4108 bytes> on 52 rows | Shown",
        ],
    ),
    (
        "more-targets-than-the-limit",
        &["Incomplete: Number 1234 x4095, Number 2222"],
    ),
    (
        "neighbouring-links",
        &["Complete: Link x, Link y, Link x, Link y"],
    ),
    ("number", &["Complete: Number 1234, Number 9876543210"]),
    (
        "one-link-over-the-window",
        &["Complete: Link <39761 bytes> on 100 rows"],
    ),
    (
        "one-link-over-two-that-differed",
        &["Complete: Link xx x2", "Complete: Link xxxx | Shown, Gone"],
    ),
    (
        "overwritten-scrolled-away-and-shown",
        &[
            "Complete: Number 1111, Number 2222, Number 3333",
            "Complete: Number 3333 | Gone x2, Shown",
        ],
    ),
    (
        "resized-after-finding",
        &[
            "Complete: Number 1234, Ipv4 10.0.0.1",
            "Complete: Number 1234, Ipv4 10.0.0.1 on 2 rows | Gone x2",
        ],
    ),
    ("row-over-the-limit", &["Incomplete: Number 1234"]),
    (
        "same-address-under-other-ids",
        &[
            "Complete: Link x, Link y",
            "Complete: Link x, Link y | Gone x2",
        ],
    ),
    (
        "same-id-over-other-addresses",
        &[
            "Complete: Link x, Link y",
            "Complete: Link x, Link y | Gone x2",
        ],
    ),
    (
        "same-text-under-another-link",
        &["Complete: Link docs", "Complete: Link docs | Gone"],
    ),
    (
        "second-half-of-a-link-changed",
        &["Complete: Link xxxx", "Complete: Link xx x2 | Gone"],
    ),
    (
        "sized-text-between-narrow-margins",
        &["Complete: Ipv6 fe80::1%eth0"],
    ),
    (
        "sized-text-block",
        &[
            "Complete: Number 1234, Ipv4 10.0.0.1",
            "Complete: Ipv4 10.0.0.1 | Gone, Shown",
        ],
    ),
    (
        "target-text-moved-right-of-its-start",
        &["Complete: Number 1234", "Complete: Number 1234 | Gone"],
    ),
    ("two-targets-in-one-block", &["Incomplete: Ipv4 10.0.0.1"]),
    ("url", &["Complete: Link https://a.b/x, Link file:///tmp/a"]),
    ("window-over-the-scan-limit", &["Incomplete: Number 2222"]),
    (
        "wrapped-target",
        &["Complete: Hash 3f786850e387550fdab836ed7e6dc881de23001b on 5 rows"],
    ),
];

#[test]
fn every_seed_finds_what_its_name_says() {
    let seeds = corpus_files::seeds("hint_targets");
    let names: Vec<&str> = seeds.iter().map(|(name, _)| name.as_str()).collect();
    let listed: Vec<&str> = STORIES.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, listed);
    for ((name, data), (_, wanted)) in seeds.iter().zip(STORIES) {
        assert_eq!(story(data), *wanted, "{name}");
    }
}

#[test]
fn every_seed_passes_the_oracles() {
    let mut session = Session::new(Counting::LeftOut);
    for (name, data) in corpus_files::seeds("hint_targets") {
        assert_eq!(session.run(&data), Ok(()), "{name}");
    }
}
