//! Lichess study PGN: multi-chapter documents with commentary and board shapes.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::board_marks::{ArrowRole, BoardArrow, MarkColor};
use crate::database::StudyDatabase;
use crate::move_tree::MoveTree;
use crate::pgn::{self, Refused};
use crate::study_doc::{self, Chapter, Study};

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct LichessImportReport {
    pub files: usize,
    pub studies: usize,
    pub chapters: usize,
    pub skipped: usize,
    /// Chapters that could not be read, and files of which nothing could.
    pub refused: Refused,
}

pub fn looks_like_lichess_study(text: &str) -> bool {
    text.contains("[StudyName ") || text.contains("[ChapterName ")
}

/// The studies of a text with the chapters that can be read, and what is wrong with the others.
pub fn parse_studies(text: &str) -> Result<(Vec<Study>, Refused), String> {
    types::init();
    let mut grouped: BTreeMap<String, Study> = BTreeMap::new();
    let mut refused = Refused::default();
    for block in pgn::split_games(text) {
        let (study_id, study_name, chapter) = match parse_chapter_block(block) {
            Ok(read) => read,
            Err((chapter, error)) => {
                refused.add(format!("“{chapter}”: {error}"));
                continue;
            }
        };
        let entry = grouped.entry(study_id.clone()).or_insert_with(|| Study {
            id: study_id,
            title: study_name,
            chapters: Vec::new(),
            source_key: String::new(),
            annotator: chapter.annotator.clone(),
        });
        if entry.annotator.is_empty() {
            entry.annotator = chapter.annotator.clone();
        }
        add_chapter(&mut entry.chapters, chapter);
    }
    if !grouped.is_empty() {
        return Ok((grouped.into_values().collect(), refused));
    }
    Err(if refused.count > 0 {
        refused.why
    } else {
        "PGN does not contain a Lichess study chapter".to_owned()
    })
}

/// Adds a chapter under an id of its own. One that is there already is not added again.
fn add_chapter(chapters: &mut Vec<Chapter>, mut chapter: Chapter) {
    let id = chapter.id.clone();
    for copy in 2.. {
        let Some(other) = chapters.iter().find(|other| other.id == chapter.id) else {
            break;
        };
        if *other == chapter {
            return;
        }
        chapter.id = study_doc::hash_id(&format!("{id}-{copy}"));
    }
    chapters.push(chapter);
}

pub fn export_study(study: &Study) -> String {
    let mut out = String::new();
    for chapter in &study.chapters {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!(
            "[Event \"{}: {}\"]\n[Result \"*\"]\n[Variant \"Standard\"]\n[StudyName \"{}\"]\n[ChapterName \"{}\"]\n",
            escape_tag(&study.title),
            escape_tag(&chapter.title),
            escape_tag(&study.title),
            escape_tag(&chapter.title),
        ));
        if !chapter.eco.is_empty() {
            out.push_str(&format!("[ECO \"{}\"]\n", escape_tag(&chapter.eco)));
        }
        if !chapter.opening.is_empty() {
            out.push_str(&format!("[Opening \"{}\"]\n", escape_tag(&chapter.opening)));
        }
        if !chapter.annotator.is_empty() {
            out.push_str(&format!(
                "[Annotator \"{}\"]\n",
                escape_tag(&chapter.annotator)
            ));
        }
        if !chapter.chapter_url.is_empty() {
            out.push_str(&format!(
                "[ChapterURL \"{}\"]\n",
                escape_tag(&chapter.chapter_url)
            ));
        }
        if !chapter.orientation.is_empty() {
            out.push_str(&format!(
                "[Orientation \"{}\"]\n",
                escape_tag(&chapter.orientation)
            ));
        }
        out.push_str(&crate::game_export::start_tags(&chapter.start_fen));
        out.push('\n');
        if !chapter.chapter_notes.is_empty() {
            out.push_str(&format!(
                "{{ {} }} ",
                pgn::as_comment(&chapter.chapter_notes)
            ));
        }
        let moves = chapter.tree.to_pgn();
        if moves.is_empty() {
            out.push_str("*\n");
        } else {
            out.push_str(&moves);
            out.push_str(" *\n");
        }
    }
    out
}

pub fn import_studies_from_dir(
    database: &mut StudyDatabase,
    dir: impl AsRef<Path>,
) -> Result<LichessImportReport, String> {
    let mut report = LichessImportReport::default();
    let Ok(entries) = fs::read_dir(dir.as_ref()) else {
        return Ok(report);
    };
    let mut paths: Vec<_> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pgn"))
        })
        .collect();
    paths.sort();
    for path in paths {
        report.files += 1;
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                report.skipped += 1;
                report.refused.add(format!("{}: {error}", path.display()));
                continue;
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        if !looks_like_lichess_study(&text) {
            report.skipped += 1;
            continue;
        }
        let source_key = path.to_string_lossy().into_owned();
        match parse_studies(&text) {
            Ok((studies, refused)) => {
                report.refused.and(refused);
                for mut study in studies {
                    study.source_key = source_key.clone();
                    report.chapters += study.chapters.len();
                    database.add_study(study)?;
                    report.studies += 1;
                }
            }
            Err(error) => {
                report.skipped += 1;
                report.refused.add(format!("{}: {error}", path.display()));
            }
        }
    }
    Ok(report)
}

pub fn shape_color(code: char) -> MarkColor {
    match code {
        'G' | 'g' => MarkColor::Green,
        'R' | 'r' => MarkColor::Red,
        'Y' | 'y' => MarkColor::Gold,
        'B' | 'b' => MarkColor::Blue,
        _ => MarkColor::Orange,
    }
}

pub fn shapes_to_marks(shapes: &[String]) -> (Vec<BoardArrow>, Vec<types::Square>) {
    let (arrows, marks) = read_shapes(shapes, ArrowRole::Coach);
    (
        arrows,
        marks.into_iter().map(|(square, _)| square).collect(),
    )
}

/// A shape that makes no sense is left out.
fn read_shapes(
    shapes: &[String],
    role: ArrowRole,
) -> (Vec<BoardArrow>, Vec<(types::Square, MarkColor)>) {
    let square = |text: Option<&str>| text?.parse::<types::Square>().ok();
    let color = |token: &str| token.chars().next().map(shape_color);
    let (mut arrows, mut marks) = (Vec::new(), Vec::new());
    for shape in shapes {
        if let Some(token) = shape.strip_prefix("cal:") {
            if let (Some(color), Some(from), Some(to)) = (
                color(token),
                square(token.get(1..3)),
                square(token.get(3..5)),
            ) {
                arrows.push(BoardArrow::new(from, to, color, role));
            }
        } else if let Some(token) = shape.strip_prefix("csl:")
            && let (Some(color), Some(square)) = (color(token), square(token.get(1..3)))
        {
            marks.push((square, color));
        }
    }
    (arrows, marks)
}

/// What a person drew on a board, as it is written into comments. Lichess has four colours.
pub fn drawings_to_shapes(
    arrows: &[BoardArrow],
    marks: &[(types::Square, MarkColor)],
) -> Vec<String> {
    let code = |color: MarkColor| match color {
        MarkColor::Red => 'R',
        MarkColor::Gold | MarkColor::Orange => 'Y',
        MarkColor::Blue | MarkColor::Cyan | MarkColor::Purple => 'B',
        MarkColor::Green | MarkColor::Gray => 'G',
    };
    let own = arrows.iter().filter(|arrow| arrow.role == ArrowRole::User);
    let arrows = own.map(|arrow| {
        let (from, to) = (arrow.from, arrow.to);
        format!("cal:{}{from}{to}", code(arrow.color))
    });
    let marks = marks.iter();
    arrows
        .chain(marks.map(|(square, color)| format!("csl:{}{square}", code(*color))))
        .collect()
}

/// The same way back, as drawings that can be changed again.
pub fn shapes_to_drawings(shapes: &[String]) -> (Vec<BoardArrow>, Vec<(types::Square, MarkColor)>) {
    read_shapes(shapes, ArrowRole::User)
}

pub fn lichess_study_id(chapter_url: &str) -> Option<String> {
    let path = chapter_url.split("://").last().unwrap_or(chapter_url);
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    while let Some(part) = parts.next() {
        if part.eq_ignore_ascii_case("study")
            && let Some(id) = parts.next()
            && id.len() >= 6
        {
            return Some(id.to_owned());
        }
    }
    None
}

/// The id and the name of its study, and the chapter. An error comes with the name of the chapter.
fn parse_chapter_block(block: &str) -> Result<(String, String, Chapter), (String, String)> {
    let (lines, movetext) = pgn::tags_and_moves(block);
    let tags = lines
        .filter_map(|line| pgn::parse_tag(line).ok())
        .collect::<BTreeMap<_, _>>();
    let study_name = tag(&tags, "StudyName")
        .or_else(|| study_title_from_event(&tag(&tags, "Event")))
        .unwrap_or_else(|| "Imported study".to_owned());
    let chapter_name = tag(&tags, "ChapterName")
        .or_else(|| chapter_title_from_event(&tag(&tags, "Event"), &study_name))
        .unwrap_or_else(|| "Chapter".to_owned());
    let chapter_url = tag(&tags, "ChapterURL").unwrap_or_default();
    let study_id =
        lichess_study_id(&chapter_url).unwrap_or_else(|| study_doc::hash_id(&study_name));
    let (variant, fen) = (tag(&tags, "Variant"), tag(&tags, "FEN"));
    let read = pgn::tagged_start(variant.as_deref(), fen.as_deref()).and_then(|start_fen| {
        let (preamble, tree) = parse_chapter_tree(&start_fen, movetext)?;
        Ok((start_fen, preamble, tree))
    });
    let (start_fen, preamble, tree) = match read {
        Ok(read) => read,
        Err(error) => return Err((chapter_name, error)),
    };
    let mut chapter = Chapter::new(chapter_name, start_fen, tree);
    if !chapter_url.is_empty() {
        chapter.id = study_doc::hash_id(&chapter_url);
        chapter.chapter_url = chapter_url;
    }
    chapter.annotator = tag(&tags, "Annotator").unwrap_or_default();
    chapter.eco = tag(&tags, "ECO").unwrap_or_default();
    chapter.opening = tag(&tags, "Opening").unwrap_or_default();
    chapter.orientation = tag(&tags, "Orientation").unwrap_or_default();
    chapter.chapter_notes = preamble;
    Ok((study_id, study_name, chapter))
}

fn parse_chapter_tree(start_fen: &str, movetext: &str) -> Result<(String, MoveTree), String> {
    let (preamble, rest) = split_preamble(movetext);
    let rest = rest.trim();
    let tree = if rest.is_empty() || rest == "*" || is_result_only(rest) {
        MoveTree {
            start_fen: start_fen.to_owned(),
            children: Vec::new(),
        }
    } else {
        MoveTree::from_pgn(start_fen, rest)?
    };
    Ok((preamble, tree))
}

fn is_result_only(movetext: &str) -> bool {
    matches!(movetext, "*" | "1-0" | "0-1" | "1/2-1/2")
}

fn split_preamble(movetext: &str) -> (String, &str) {
    let comment = movetext.trim_start().strip_prefix('{');
    match comment.and_then(|text| Some((text, pgn::comment_end(text)?))) {
        Some((text, end)) => (
            pgn::comment_text(&text[..end]),
            text[end + 1..].trim_start(),
        ),
        None => (String::new(), movetext),
    }
}

fn tag(tags: &BTreeMap<String, String>, name: &str) -> Option<String> {
    tags.get(name)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn study_title_from_event(event: &Option<String>) -> Option<String> {
    event.as_ref().and_then(|event| {
        event
            .split_once(':')
            .map(|(title, _)| title.trim().to_owned())
            .filter(|title| !title.is_empty())
    })
}

fn chapter_title_from_event(event: &Option<String>, study_name: &str) -> Option<String> {
    event.as_ref().and_then(|event| {
        event
            .strip_prefix(&format!("{study_name}:"))
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(ToOwned::to_owned)
    })
}

fn escape_tag(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAFFORD: &str = r#"
[Event "Stafford Gambit Traps: Oh no my queen!"]
[Result "*"]
[StudyName "Stafford Gambit Traps"]
[ChapterName "Oh no my queen!"]
[ChapterURL "https://lichess.org/study/whCVdUeM/Ue5KaLXB"]
[Annotator "https://lichess.org/@/EricRosen"]
[ECO "C42"]
[Opening "Petrov's Defense: Stafford Gambit"]

1. e4 e5 2. Nf3 Nf6 3. Nxe5 Nc6 { The Stafford Gambit } 4. Nxc6 dxc6 5. d3 Bc5 6. Bg5? Nxe4!! { Oh no! My queen! } 7. Bxd8 (7. dxe4 Bxf2+! { [%cal Gd8d1,Re1d1] } 8. Kxf2 Qxd1 $19) 7... Bxf2+ *
"#;

    #[test]
    fn drawings_come_back_from_a_comment() {
        use types::Square;
        let arrow = |from, to, color| BoardArrow::new(from, to, color, ArrowRole::User);
        let arrows = vec![
            arrow(Square::E2, Square::E4, MarkColor::Green),
            arrow(Square::D1, Square::H5, MarkColor::Blue),
        ];
        let marks = vec![(Square::F7, MarkColor::Red)];
        let shapes = drawings_to_shapes(&arrows, &marks);
        assert_eq!(shapes, ["cal:Ge2e4", "cal:Bd1h5", "csl:Rf7"]);
        assert_eq!(shapes_to_drawings(&shapes), (arrows, marks));
        let broken = ["csl:R", "csl:éé", "cal:ééé", "cal:Gx9y9"].map(str::to_owned);
        assert_eq!(shapes_to_drawings(&broken), (vec![], vec![]));
        assert_eq!(shapes_to_marks(&broken), (vec![], vec![]));
    }

    #[test]
    fn parse_groups_chapters_and_keeps_commentary() {
        types::init();
        let (studies, _) = parse_studies(STAFFORD).expect("parse");
        assert_eq!(studies.len(), 1);
        let study = &studies[0];
        assert_eq!(study.id, "whCVdUeM");
        assert_eq!(study.title, "Stafford Gambit Traps");
        assert_eq!(study.chapters.len(), 1);
        let chapter = &study.chapters[0];
        assert_eq!(chapter.title, "Oh no my queen!");
        assert_eq!(chapter.eco, "C42");
        assert!(chapter.annotator.contains("EricRosen"));
        let bg5 = chapter
            .tree
            .node_at(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
            .expect("Bg5");
        assert_eq!(bg5.san, "Bg5");
        assert_eq!(bg5.glyphs, "?");
        let nxe4 = &bg5.children[0];
        assert_eq!(nxe4.san, "Nxe4");
        assert_eq!(nxe4.glyphs, "!!");
        assert!(nxe4.comment.contains("Oh no"));
        let dxe4 = nxe4
            .children
            .iter()
            .find(|node| node.san == "dxe4")
            .expect("sideline");
        let bxf2 = dxe4
            .children
            .iter()
            .find(|node| node.san.starts_with("Bxf2"))
            .expect("Bxf2");
        assert!(bxf2.shapes.iter().any(|shape| shape.starts_with("cal:")));
    }

    #[test]
    fn export_round_trips_study_tags() {
        types::init();
        let (studies, _) = parse_studies(STAFFORD).expect("parse");
        let pgn = export_study(&studies[0]);
        assert!(pgn.contains("[StudyName \"Stafford Gambit Traps\"]"));
        assert!(pgn.contains("[ChapterName \"Oh no my queen!\"]"));
        assert!(pgn.contains("Nxe4"));
        let (again, _) = parse_studies(&pgn).expect("reparse");
        assert_eq!(again[0].chapters[0].title, "Oh no my queen!");
    }

    #[test]
    fn import_dir_indexes_lichess_pgns() {
        types::init();
        let root = std::env::temp_dir().join(format!(
            "mujrim-lichess-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("lichess_study_demo.pgn"), STAFFORD).unwrap();
        fs::write(root.join("plain.pgn"), "[Event \"X\"]\n\n1. e4 e5 1-0\n").unwrap();
        let mut db = StudyDatabase::open(root.join("library")).unwrap();
        let report = import_studies_from_dir(&mut db, &root).unwrap();
        assert_eq!(report.files, 2);
        assert_eq!(report.studies, 1);
        assert_eq!(report.chapters, 1);
        assert_eq!(report.skipped, 1);
        assert_eq!(db.list_studies().unwrap().len(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn study_id_parses_lichess_chapter_url() {
        assert_eq!(
            lichess_study_id("https://lichess.org/study/whCVdUeM/Ue5KaLXB").as_deref(),
            Some("whCVdUeM")
        );
    }

    #[test]
    fn comment_only_intro_chapter_keeps_notes() {
        types::init();
        let pgn = r#"
[Event "The Positional Library #1: Introduction"]
[StudyName "The Positional Library #1"]
[ChapterName "Introduction"]
[ChapterURL "https://lichess.org/study/2NjE96GW/WvmouVmi"]
[FEN "8/r1r1rrr1/r1r2r2/rrr2r2/r1r2r2/r1r2r2/r1r1rrr1/8 w - - 0 1"]
[SetUp "1"]

{ Hey everyone. Thanks for reading this first chapter. }

*
"#;
        let (studies, _) = parse_studies(pgn).expect("parse intro");
        assert_eq!(studies[0].chapters.len(), 1);
        let chapter = &studies[0].chapters[0];
        assert!(chapter.tree.children.is_empty());
        assert!(chapter.chapter_notes.contains("Hey everyone"));
        assert!(chapter.start_fen.starts_with("8/r1r1rrr1"));
    }

    #[test]
    fn indexes_lichess_downloads_when_present() {
        types::init();
        let dir = std::path::Path::new("/home/hamdiz/Downloads");
        if !dir.is_dir() {
            return;
        }
        let pgns = fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.starts_with("lichess_study_") && name.ends_with(".pgn")
                    })
            })
            .count();
        if pgns == 0 {
            return;
        }
        let root = std::env::temp_dir().join(format!(
            "mujrim-lichess-dl-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&root).unwrap();
        let mut db = StudyDatabase::open(root.join("library")).unwrap();
        let mut failed = Vec::new();
        for path in fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|e| e.path()))
        {
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("lichess_study_") && name.ends_with(".pgn"))
            {
                let text = fs::read_to_string(&path).unwrap();
                if let Err(error) = parse_studies(&text) {
                    failed.push(format!("{}: {error}", path.display()));
                }
            }
        }
        let report = import_studies_from_dir(&mut db, dir).unwrap();
        assert!(
            failed.is_empty(),
            "Lichess Downloads PGNs failed to parse: {}",
            failed.join(" | ")
        );
        assert!(
            report.studies >= pgns,
            "expected at least {pgns} studies, got {}",
            report.studies
        );
        assert!(
            report.chapters >= 200,
            "Downloads studies should keep every chapter, got {}",
            report.chapters
        );
        assert_eq!(db.list_studies().unwrap().len(), report.studies);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_tag_of_one_quote_is_passed_over() {
        assert!(pgn::parse_tag("[White \"]").is_err());
        let named = ("White".to_owned(), String::new());
        assert_eq!(pgn::parse_tag("[White \"\"]"), Ok(named));
    }

    fn chapter(title: &str, movetext: &str) -> String {
        format!("[StudyName \"S\"]\n[ChapterName \"{title}\"]\n\n{movetext}\n\n")
    }

    #[test]
    fn no_chapter_is_lost_without_a_word() {
        let text = [
            chapter("Chapter 1", "1. e4 e5 *"),
            chapter("Chapter 1", "1. d4 d5 *"),
            chapter("Chapter 1", "1. e4 e5 *"),
            chapter("Broken", "1. e4 Ke4 *"),
            chapter("Chapter 2", "1. c4 { a\n[%clk 0:10:00] } e5 *"),
        ]
        .concat();
        let (studies, refused) = parse_studies(&text).expect("a study");
        let chapters = &studies[0].chapters;
        let lines = chapters.iter().map(|chapter| chapter.tree.mainline());
        let wanted = [["e2e4", "e7e5"], ["d2d4", "d7d5"], ["c2c4", "e7e5"]];
        assert_eq!(lines.collect::<Vec<_>>(), wanted);
        assert_ne!(chapters[0].id, chapters[1].id);
        assert_eq!(refused.count, 1);
        assert!(refused.why.starts_with("“Broken”: "), "{}", refused.why);

        // The same file gives the same ids, so that it can be read again.
        assert_eq!(parse_studies(&text).expect("again").0, studies);
        let again = parse_studies(&export_study(&studies[0])).expect("its export");
        assert_eq!(again.0[0].chapters.len(), 3);
    }

    #[test]
    fn braces_and_quotes_survive_an_export() {
        let text = chapter("A \\\"good\\\" one", "{ :-{ } 1. e4 { a \\} b } e5 *");
        let (mut studies, _) = parse_studies(&text).expect("a study");
        let read = &mut studies[0].chapters[0];
        assert_eq!(read.title, "A \"good\" one");
        assert_eq!(read.chapter_notes, ":-{");
        assert_eq!(read.tree.children[0].comment, "a } b");
        read.chapter_notes = "{x}".to_owned();
        let (again, _) = parse_studies(&export_study(&studies[0])).expect("its export");
        let again = &again[0].chapters[0];
        assert_eq!(again.title, "A \"good\" one");
        assert_eq!(again.chapter_notes, "{x)");
        assert_eq!(again.tree.children[0].comment, "a ) b");
        assert_eq!(again.tree.mainline(), ["e2e4", "e7e5"]);
    }
}
