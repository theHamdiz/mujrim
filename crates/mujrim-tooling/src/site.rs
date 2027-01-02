//! What has to hold for the website in `docs`, which GitHub Pages builds.

use std::fs;
use std::path::{Path, PathBuf};

const ADDRESS: &str = "https://mujrim.cc/";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(file: impl AsRef<Path>) -> String {
    let path = root().join("docs").join(file);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The guides, which are all Markdown files of the folder.
fn guides() -> Vec<String> {
    let mut guides: Vec<String> = fs::read_dir(root().join("docs"))
        .expect("the folder docs")
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".md"))
        .collect();
    guides.sort();
    guides
}

/// What stands between `before` and `after`, everywhere in a text.
fn between<'a>(text: &'a str, before: &str, after: char) -> Vec<&'a str> {
    text.split(before)
        .skip(1)
        .filter_map(|rest| rest.split(after).next())
        .collect()
}

/// Whether a link of a page leads to something in `docs`.
fn leads_somewhere(link: &str, page: &str) -> bool {
    let link = link.trim_start_matches("./");
    let (file, part) = link.split_once('#').unwrap_or((link, ""));
    if file.is_empty() {
        return part.is_empty()
            || page.contains(&format!("id=\"{part}\""))
            || headings(page).any(|heading| heading == part);
    }
    let docs = root().join("docs");
    let guide = docs.join(file.replace(".html", ".md"));
    match std::fs::read_to_string(guide) {
        Ok(guide) => part.is_empty() || headings(&guide).any(|heading| heading == part),
        Err(_) => docs.join(file).is_file(),
    }
}

/// The names that the website gives to the headings of a guide.
fn headings(guide: &str) -> impl Iterator<Item = String> {
    guide
        .lines()
        .filter(|line| line.starts_with('#'))
        .map(|line| {
            line.trim_start_matches('#')
                .trim()
                .to_lowercase()
                .chars()
                .filter(|letter| letter.is_alphanumeric() || " -".contains(*letter))
                .map(|letter| if letter == ' ' { '-' } else { letter })
                .collect()
        })
}

/// GitHub answers under the address in `CNAME`, and the pages have to say the same one.
#[test]
fn the_site_has_one_address() {
    let domain = read("CNAME");
    assert_eq!(ADDRESS, format!("https://{}/", domain.trim()));
    let config = read("_config.yml");
    let url = ADDRESS.trim_end_matches('/');
    assert!(config.contains(&format!("\nurl: {url}\nbaseurl: \"\"\n")));
}

#[test]
fn every_link_and_picture_of_the_front_page_is_there() {
    let page = read("index.html");
    let mut links = between(&page, "href=\"", '"');
    links.extend(between(&page, "src=\"", '"'));
    links.extend(between(&page, "srcset=\"", '"'));
    assert!(links.len() > 40);
    for link in links {
        assert!(
            link.starts_with("https://") || leads_somewhere(link, &page),
            "{link}"
        );
    }
    for address in between(&page, ADDRESS, '"') {
        // What follows a # names a thing in the structured data, and a command goes on after it.
        let file = address
            .split(['#', ' ', '<', ')'])
            .next()
            .unwrap_or_default();
        assert!(leads_somewhere(file, &page), "{address}");
    }
}

#[test]
fn guides_link_only_to_what_the_website_has() {
    for guide in guides() {
        let text = read(&guide);
        for link in between(&text, "](", ')') {
            assert!(
                link.starts_with("https://") || leads_somewhere(link, &text),
                "{link} in {guide}"
            );
        }
    }
}

#[test]
fn every_guide_has_a_title_a_place_in_the_list_and_an_address() {
    let settings = read("_config.yml");
    let map = read("sitemap.xml");
    let listed = settings
        .lines()
        .find(|line| line.starts_with("guides:"))
        .expect("the list of guides");
    for guide in guides() {
        assert!(
            settings.contains(&format!("{{ path: {guide} }}")),
            "{guide}"
        );
        assert!(listed.contains(&guide), "{guide}");
        let address = format!("{ADDRESS}{}", guide.replace(".md", ".html"));
        assert!(map.contains(&format!("<loc>{address}</loc>")), "{guide}");
    }
    assert_eq!(map.matches("<loc>").count(), guides().len() + 1);
}

#[test]
fn the_board_has_a_picture_for_every_verdict_and_piece() {
    let board = read("site/board.js");
    let moves = board
        .split_once("const MOVES = [")
        .and_then(|(_, rest)| rest.split_once("];"))
        .expect("the moves of the game")
        .0;
    let verdicts: Vec<&str> = moves
        .lines()
        .filter_map(|line| line.split('"').nth(3))
        .collect();
    assert_eq!(verdicts.len(), 10);
    for verdict in verdicts {
        let seal = format!("docs/site/seals/{verdict}.svg");
        assert!(root().join(&seal).is_file(), "{seal}");
    }
    same_files(
        "crates/mujrim-hub/assets/pieces/cburnett",
        "docs/site/pieces",
    );
    same_files(
        "crates/mujrim-hub/assets/personalities",
        "docs/site/characters",
    );
}

/// The website and the app show the same pictures.
fn same_files(app: &str, website: &str) {
    let mut count = 0;
    for file in fs::read_dir(root().join(app)).expect(app).flatten() {
        let shown = fs::read(root().join(website).join(file.file_name()));
        assert_eq!(fs::read(file.path()).ok(), shown.ok(), "{:?}", file.path());
        count += 1;
    }
    assert!(count > 6);
}

#[test]
fn results_are_those_of_the_guide() {
    let page = read("index.html");
    let guide = read("engines.md");
    let rows = between(&page, "<th scope=\"row\">", '<');
    assert_eq!(rows.len(), 5);
    for engine in rows {
        let row = page
            .split_once(&format!("<th scope=\"row\">{engine}</th>"))
            .and_then(|(_, rest)| rest.split_once("</tr>"))
            .expect(engine)
            .0;
        let cells = between(row, "<td>", '<');
        let [_, result, games] = cells[..] else {
            panic!("{engine}: {cells:?}");
        };
        let expected = format!("| {engine} | {result} | {games} |");
        assert!(guide.contains(&expected), "{expected}");
    }
}

/// Width and height of a PNG or JPEG file.
fn size_of_picture(path: &Path) -> (u32, u32) {
    let bytes = fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let number = |at: usize, length: usize| {
        bytes[at..at + length]
            .iter()
            .fold(0, |number, byte| number << 8 | u32::from(*byte))
    };
    if bytes.starts_with(b"\x89PNG") {
        return (number(16, 4), number(20, 4));
    }
    let mut at = 2;
    while !matches!(bytes[at + 1], 0xC0..=0xC2) {
        at += 2 + number(at + 2, 2) as usize;
    }
    (number(at + 7, 2), number(at + 5, 2))
}

#[test]
fn every_page_has_a_card_for_its_links() {
    let site = root().join("docs/site");
    for guide in guides() {
        let card = site.join("cards").join(guide.replace(".md", ".jpg"));
        assert_eq!(size_of_picture(&card), (1200, 630), "{guide}");
    }
    assert_eq!(size_of_picture(&site.join("share.jpg")), (1200, 630));

    let preview = root().join("assets/branding/social-preview.png");
    assert_eq!(size_of_picture(&preview), (1280, 640));
    // GitHub takes nothing larger.
    assert!(fs::metadata(preview).expect("the preview").len() < 1_000_000);
}

#[test]
fn programs_can_read_all_guides_at_once() {
    let all = read("llms-full.txt");
    let summary = read("llms.txt");
    for guide in guides() {
        let current = all.contains(&read(&guide));
        assert!(current, "run scripts/join-guides.sh after changing {guide}");
        let address = format!("{ADDRESS}{}", guide.replace(".md", ".html"));
        assert!(summary.contains(&format!("({address})")), "{guide}");
    }
}

#[test]
fn the_website_installs_what_the_repository_has() {
    for script in ["install.sh", "install.ps1"] {
        let here = read(Path::new("..").join(script));
        assert!(
            here == read(script),
            "run scripts/join-guides.sh after changing {script}"
        );
        // No page says which letters a script is written in.
        assert!(here.is_ascii(), "{script}");
        let address = format!("https://mujrim.cc/{script}");
        for page in ["../README.md", "index.html", "install.md"] {
            let text = read(page);
            assert!(text.contains(&address), "{page}");
            assert!(!text.contains("raw.githubusercontent.com"), "{page}");
        }
    }
}

#[test]
fn what_the_pages_say_about_themselves_can_be_read() {
    let page = read("index.html");
    let data = page
        .split_once("<script type=\"application/ld+json\">")
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .expect("the structured data")
        .0;
    let data: serde_json::Value = serde_json::from_str(data).expect("valid JSON");
    let kinds: Vec<_> = data["@graph"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|thing| thing["@type"].as_str())
        .collect();
    assert_eq!(
        kinds,
        [
            "WebSite",
            "Person",
            "SoftwareApplication",
            "SoftwareSourceCode"
        ]
    );
    // Every heading of this page becomes a question for search engines.
    for heading in read("faq.md").lines().filter(|line| line.starts_with("##")) {
        assert!(heading.ends_with('?'), "{heading}");
    }
}
