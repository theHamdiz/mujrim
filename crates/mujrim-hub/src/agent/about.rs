//! What the app is, and how to support it.

use serde_json::{Value, json};

use super::Tool;
use super::input::{input, tool};
use crate::app_core::about::{self, Link};

pub const TOOLS: &[Tool] = &[tool!(
    "app.about",
    About,
    show,
    "Return the version of the app, what its names mean, the address of its source code, its \
     sponsors, and the ways to support it: pages for donations and wallets for cryptocurrencies.",
)];

input!(About {
    /// Also return the QR code of each wallet as an SVG picture. Default: false.
    codes: Option<bool>,
});

fn show(input: About) -> Result<Value, String> {
    let codes = input.codes.unwrap_or(false);
    let link = |link: &Link| json!({"name": link.name, "url": link.url});
    let wallets = about::WALLETS.iter().map(|wallet| {
        let mut shown = json!({
            "coin": wallet.coin,
            "symbol": wallet.symbol,
            "network": wallet.network,
            "address": wallet.address,
        });
        if codes {
            shown["code_svg"] = json!(about::code_svg(wallet.address));
        }
        shown
    });
    Ok(json!({
        "version": about::VERSION,
        "source": link(&about::SOURCE),
        "names": about::NAMES
            .iter()
            .map(|(name, meaning)| json!({"name": name, "meaning": meaning}))
            .collect::<Vec<_>>(),
        "sponsors": about::SPONSORS
            .iter()
            .map(|sponsor| link(&sponsor.link))
            .collect::<Vec<_>>(),
        "become_a_sponsor": link(&about::BECOME_SPONSOR),
        "support": about::SUPPORT.iter().map(link).collect::<Vec<_>>(),
        "wallets": wallets.collect::<Vec<_>>(),
        "note": about::SHARED_ADDRESS,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::call;

    #[test]
    fn the_app_tells_where_it_comes_from() {
        let plain = call("app.about", json!({}));
        assert_eq!(plain["version"], about::VERSION);
        assert_eq!(plain["source"]["url"], about::SOURCE.url);
        assert_eq!(plain["names"][1]["name"], "Ateed");
        assert_eq!(plain["become_a_sponsor"]["url"], about::BECOME_SPONSOR.url);
        assert!(plain["wallets"][0].get("code_svg").is_none());
        let codes = call("app.about", json!({"codes": true}));
        for (wallet, known) in codes["wallets"]
            .as_array()
            .expect("wallets")
            .iter()
            .zip(&about::WALLETS)
        {
            assert_eq!(wallet["address"], known.address);
            assert!(
                wallet["code_svg"]
                    .as_str()
                    .is_some_and(|svg| svg.starts_with("<svg"))
            );
        }
    }
}
