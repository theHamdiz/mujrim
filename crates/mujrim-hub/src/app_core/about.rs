//! What the app says about itself: its version, where it comes from and how to support it.

use qrcodegen::{QrCode, QrCodeEcc};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Link {
    pub name: &'static str,
    pub url: &'static str,
}

pub const SOURCE: Link = Link {
    name: "GitHub",
    url: "https://github.com/theHamdiz/mujrim",
};

pub const SUPPORT: [Link; 2] = [
    Link {
        name: "Ko-fi",
        url: "https://ko-fi.com/thehamdiz",
    },
    Link {
        name: "Patreon",
        url: "https://www.patreon.com/cw/theHamdiz",
    },
];

/// What the names mean.
pub const NAMES: [(&str, &str); 2] = [
    (
        "Mujrim",
        "Arabic for a culprit, somebody guilty of a crime.",
    ),
    (
        "Ateed",
        "Arabic for ready and always present. The Quran uses the word for the watcher who is there \
         for everything a person says (50:18), and by tradition it is a name of the angels who \
         write down what people do. So the culprit plays, and Ateed misses none of the moves.",
    ),
];

/// Somebody who pays so that Mujrim stays free. They have no say in what it recommends.
pub struct Sponsor {
    pub link: Link,
    /// A word about them.
    pub about: &'static str,
}

/// The README, between the headings Sponsors and Support Mujrim, and the website show the same.
pub const SPONSORS: &[Sponsor] = &[];

/// The form for those who want to be one.
pub const BECOME_SPONSOR: Link = Link {
    name: "Become a sponsor",
    url: "https://github.com/theHamdiz/mujrim/issues/new?template=sponsor.yml",
};

/// Where a gift in a cryptocurrency can be sent.
pub struct Wallet {
    pub coin: &'static str,
    pub symbol: &'static str,
    pub network: &'static str,
    pub address: &'static str,
}

pub const WALLETS: [Wallet; 4] = [
    Wallet {
        coin: "Bitcoin",
        symbol: "BTC",
        network: "Bitcoin network",
        address: "bc1q8awvdhgf9tugta3nmkapxjncupt3fx0uflgdud",
    },
    Wallet {
        coin: "Ethereum",
        symbol: "ETH",
        network: "Ethereum network",
        address: "0xd28eC8C93Ff7970DB23194Afc42dd140892B33D1",
    },
    Wallet {
        coin: "Solana",
        symbol: "SOL",
        network: "Solana network",
        address: "7usMyYkaV13DAvK1gbmmA5MwGjeaqHNuJ9yGb4hjBV8Q",
    },
    Wallet {
        coin: "BNB",
        symbol: "BNB",
        network: "BNB Smart Chain (BEP-20)",
        address: "0xd28eC8C93Ff7970DB23194Afc42dd140892B33D1",
    },
];

impl Wallet {
    /// The address on two lines. Nothing in it says where a line could end.
    pub fn lines(&self) -> String {
        let (first, second) = self.address.split_at(self.address.len() / 2);
        format!("{first}\n{second}")
    }
}

/// What has to be known before something is sent to one of [`WALLETS`].
pub const SHARED_ADDRESS: &str =
    "Ethereum and BNB Smart Chain share one address. Check the network before you send.";

/// Work of others that the app is built on.
pub const THANKS: [(&str, &str); 4] = [
    (
        "Networks",
        "Stockfish, Reckless, Viridithas, Obsidian, PlentyChess and Akimbo. Ateed is our own.",
    ),
    (
        "Puzzles and played moves",
        "The open database of Lichess (CC0).",
    ),
    ("Pieces", "Piece sets from Lichess (AGPL)."),
    ("Window and letters", "Floem, Onest and JetBrains Mono."),
];

/// The modules around a code that have to stay empty.
const MARGIN: i32 = 4;

/// A picture of the QR code of `text`: dark on white in every theme, as cameras expect it.
pub fn code_svg(text: &str) -> Option<String> {
    let code = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
    let side = code.size() + 2 * MARGIN;
    let mut path = String::new();
    for y in 0..code.size() {
        let mut x = 0;
        while x < code.size() {
            let start = x;
            while code.get_module(x, y) {
                x += 1;
            }
            if x > start {
                let width = x - start;
                let (left, top) = (start + MARGIN, y + MARGIN);
                path.push_str(&format!("M{left} {top}h{width}v1h-{width}z"));
            }
            x += 1;
        }
    }
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {side} {side}\" \
         shape-rendering=\"crispEdges\"><path fill=\"#fff\" d=\"M0 0h{side}v{side}H0z\"/>\
         <path fill=\"#111\" d=\"{path}\"/></svg>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws a code as a camera would see it, and reads it with another library.
    fn read(svg: &str) -> String {
        const PX: u32 = 240;
        let tree =
            usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
                .expect("a picture");
        let mut pixels = resvg::tiny_skia::Pixmap::new(PX, PX).expect("room");
        let scale = PX as f32 / tree.size().width();
        let sized = resvg::tiny_skia::Transform::from_scale(scale, scale);
        resvg::render(&tree, sized, &mut pixels.as_mut());
        let (side, data) = (PX as usize, pixels.data());
        let grey = |x: usize, y: usize| data[(y * side + x) * 4];
        let mut seen = rqrr::PreparedImage::prepare_from_greyscale(side, side, grey);
        let grids = seen.detect_grids();
        assert_eq!(grids.len(), 1);
        grids[0].decode().expect("a readable code").1
    }

    #[test]
    fn every_code_leads_to_its_address() {
        for wallet in &WALLETS {
            let svg = code_svg(wallet.address).expect("a code");
            assert_eq!(read(&svg), wallet.address, "{}", wallet.coin);
        }
    }

    #[test]
    fn the_readme_and_the_website_show_the_same_codes_and_addresses() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text = |file| std::fs::read_to_string(root.join(file)).expect("a page");
        let readme = text("README.md");
        let website = text("docs/index.html");
        let names = ["bitcoin", "ethereum", "solana", "bnb"];
        for (wallet, name) in WALLETS.iter().zip(names) {
            let file = format!("donate/{name}-qr.svg");
            let svg = std::fs::read_to_string(root.join("docs").join(&file)).expect("the code");
            assert_eq!(read(&svg), wallet.address, "{file}");
            for page in [&readme, &website] {
                assert!(page.contains(&file), "{file}");
                assert!(page.contains(wallet.address), "{}", wallet.coin);
            }
            // The address that is copied is the one that is read.
            assert!(website.contains(&format!("data-copy=\"{}\"", wallet.address)));
        }
        for link in SUPPORT.iter().chain([&SOURCE]) {
            for page in [&readme, &website] {
                assert!(page.contains(link.url), "{}", link.url);
            }
        }
    }

    #[test]
    fn sponsors_and_names_are_the_same_everywhere() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text = |file| std::fs::read_to_string(root.join(file)).expect("a page");
        let (readme, website) = (text("README.md"), text("docs/index.html"));
        let form = BECOME_SPONSOR.url.rsplit_once('=').expect("a form").1;
        assert!(
            root.join(".github/ISSUE_TEMPLATE").join(form).is_file(),
            "{form}"
        );
        for page in [&readme, &website] {
            let links = SPONSORS.iter().map(|sponsor| &sponsor.link);
            for link in links.chain([&BECOME_SPONSOR]) {
                assert!(page.contains(link.url), "{}", link.url);
            }
        }
        for page in [&readme, &text("docs/faq.md")] {
            let flat = page.split_whitespace().collect::<Vec<_>>().join(" ");
            let same = "So the culprit plays, and Ateed misses none of the moves.";
            assert!(flat.contains(same) && NAMES[1].1.ends_with(same));
        }
    }

    #[test]
    fn the_sponsor_button_on_github_leads_to_the_same_pages() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let funding = std::fs::read_to_string(root.join(".github/FUNDING.yml")).expect("the file");
        let names = funding.lines().filter_map(|line| line.split_once(": "));
        let names: Vec<_> = names
            .filter(|(place, _)| *place != "github")
            .map(|(_, name)| name)
            .collect();
        assert_eq!(names.len(), SUPPORT.len());
        for (link, name) in SUPPORT.iter().zip(names) {
            assert!(link.url.ends_with(&format!("/{name}")), "{}", link.url);
        }
    }
}
