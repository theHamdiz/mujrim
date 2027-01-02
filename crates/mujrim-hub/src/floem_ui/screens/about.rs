//! What the app is, where it comes from, and how to support it.

use floem::prelude::*;
use floem::taffy::style::FlexWrap;
use floem::text::FontWeight;

use crate::app_core::about::{self, Link, Wallet};
use crate::app_core::browser;
use crate::floem_ui::state::{AppHandles, AppState};
use crate::floem_ui::{svg_cache, theme, widgets};

use super::develop::page;

const CODE_PX: f64 = 148.0;

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    // What went wrong with a link or the clipboard.
    let trouble = RwSignal::new(String::new());
    page(
        state,
        Stack::vertical().children((
            head(state, &handles, trouble),
            widgets::only_when(widgets::quiet(state, move || trouble.get()), move || {
                trouble.with(|text| !text.is_empty())
            }),
            widgets::card(state, pairs(state, "The names", &about::NAMES)),
            widgets::card(state, sponsors(state, &handles, trouble)),
            widgets::card(state, support(state, &handles, trouble)),
            widgets::card(state, wallets(state, trouble)),
            widgets::card(state, pairs(state, "Thanks to", &about::THANKS)),
        )),
    )
}

fn head(state: AppState, handles: &AppHandles, trouble: RwSignal<String>) -> impl IntoView + use<> {
    Stack::horizontal()
        .children((
            Img::new(|| updater::desktop::ICON.to_vec())
                .style(|s| s.size(72, 72).border_radius(16.0).flex_shrink(0.0f32)),
            Stack::vertical()
                .children((
                    widgets::heading("Mujrim Hub", 30.0),
                    widgets::quiet(state, || {
                        format!(
                            "Version {}. Chess engines, and a place to play, learn and prepare.",
                            about::VERSION
                        )
                    })
                    .style(|s| s.font_size(theme::TYPE_BODY)),
                ))
                .style(|s| {
                    s.flex_grow(1.0f32)
                        .flex_basis(240.0)
                        .min_width(0.0)
                        .row_gap(4.0)
                }),
            link_button(
                state,
                handles,
                &about::SOURCE,
                "Source code on GitHub",
                trouble,
                false,
            ),
        ))
        .style(|s| {
            s.width_full()
                .items_center()
                .column_gap(18.0)
                .row_gap(12.0)
                .flex_wrap(FlexWrap::Wrap)
        })
}

/// A key that opens a page in the browser. The window does not wait for it.
fn link_button(
    state: AppState,
    handles: &AppHandles,
    link: &'static Link,
    label: &'static str,
    trouble: RwSignal<String>,
    main: bool,
) -> floem::AnyView {
    let handles = handles.clone();
    let open = move || {
        trouble.set(String::new());
        let opened = handles.ask(
            "mujrim-browser",
            move || browser::open(link.url),
            move |opened| {
                if let Err(error) = opened {
                    trouble.set(error);
                }
            },
        );
        if !opened {
            trouble.set(format!("Go to {}", link.url));
        }
    };
    if main {
        widgets::primary_button(state, label, open).into_any()
    } else {
        widgets::ghost_button(state, label, open).into_any()
    }
}

fn support(
    state: AppState,
    handles: &AppHandles,
    trouble: RwSignal<String>,
) -> impl IntoView + use<> {
    let pal = move || theme::palette(state.theme());
    let [coffee, monthly] = &about::SUPPORT;
    Stack::vertical().children((
        widgets::section_label("Support Mujrim", pal),
        widgets::wrapping_label(
            || "Mujrim is free. If you enjoy it, you can help it along.".to_owned(),
            pal,
        ),
        widgets::button_row(vec![
            link_button(
                state,
                handles,
                coffee,
                "Buy a coffee on Ko-fi",
                trouble,
                true,
            ),
            link_button(state, handles, monthly, "Join on Patreon", trouble, false),
        ]),
    ))
}

fn wallets(state: AppState, trouble: RwSignal<String>) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let copied = RwSignal::new(None::<usize>);
    let cards = about::WALLETS
        .iter()
        .enumerate()
        .map(move |(at, one)| wallet(state, at, one, copied, trouble).into_any());
    Stack::vertical().children((
        widgets::section_label("Donate crypto", pal),
        widgets::quiet(state, || {
            format!(
                "Scan a code with your wallet, or copy the address. {}",
                about::SHARED_ADDRESS
            )
        }),
        Stack::horizontal().children(cards).style(|s| {
            s.width_full()
                .column_gap(16.0)
                .row_gap(20.0)
                .flex_wrap(FlexWrap::Wrap)
        }),
    ))
}

fn wallet(
    state: AppState,
    at: usize,
    wallet: &'static Wallet,
    copied: RwSignal<Option<usize>>,
    trouble: RwSignal<String>,
) -> impl IntoView {
    let code = about::code_svg(wallet.address).unwrap_or_default();
    let copy = move || match floem::Clipboard::set_contents(wallet.address.to_owned()) {
        Ok(()) => {
            trouble.set(String::new());
            copied.set(Some(at));
        }
        Err(_) => trouble.set("The clipboard is not available.".to_owned()),
    };
    Stack::vertical()
        .children((
            Canvas::new(move |cx, size| svg_cache::draw(cx, &code, size.to_rect()))
                .style(|s| s.size(CODE_PX, CODE_PX).border_radius(8.0)),
            Stack::vertical()
                .children((
                    Label::new(wallet.coin)
                        .style(|s| s.font_size(15.0).font_weight(FontWeight::SEMI_BOLD)),
                    widgets::quiet(state, || format!("{} · {}", wallet.symbol, wallet.network)),
                ))
                .style(|s| s.width_full().row_gap(2.0)),
            widgets::quiet(state, || wallet.lines())
                .style(move |s| s.font_family(state.numbers_font()).font_size(11.0)),
            Button::new()
                .children(Label::new(move || {
                    if copied.get() == Some(at) {
                        "Copied"
                    } else {
                        "Copy address"
                    }
                }))
                .on_click(move |_| copy())
                .style(move |s| {
                    let pal = theme::palette(state.theme());
                    widgets::key(s, pal, widgets::Face::Plain)
                }),
        ))
        .style(|s| {
            s.flex_grow(1.0f32)
                .flex_basis(190.0)
                .max_width(300.0)
                .min_width(0.0)
                .row_gap(10.0)
                .items_start()
        })
}

fn sponsors(
    state: AppState,
    handles: &AppHandles,
    trouble: RwSignal<String>,
) -> impl IntoView + use<> {
    let pal = move || theme::palette(state.theme());
    let known = about::SPONSORS
        .iter()
        .map(|sponsor| {
            Stack::horizontal()
                .children((
                    link_button(
                        state,
                        handles,
                        &sponsor.link,
                        sponsor.link.name,
                        trouble,
                        false,
                    ),
                    widgets::quiet(state, || sponsor.about.to_owned()),
                ))
                .style(|s| {
                    s.width_full()
                        .items_center()
                        .column_gap(12.0)
                        .row_gap(4.0)
                        .flex_wrap(FlexWrap::Wrap)
                })
                .into_any()
        })
        .collect::<Vec<_>>();
    let become_one = link_button(
        state,
        handles,
        &about::BECOME_SPONSOR,
        about::BECOME_SPONSOR.name,
        trouble,
        false,
    );
    Stack::vertical().children((
        widgets::section_label("Sponsors", pal),
        widgets::wrapping_label(
            || {
                "Your name or logo can stand here, in the README and on the website, with a link \
                 to your page. Sponsors help to keep Mujrim free, and have no say in results, \
                 reviews or what it recommends."
                    .to_owned()
            },
            pal,
        ),
        Stack::vertical()
            .children(known)
            .style(|s| s.width_full().row_gap(8.0)),
        widgets::button_row(vec![become_one]),
    ))
}

/// Words on the left and what belongs to them on the right.
fn pairs(
    state: AppState,
    title: &'static str,
    rows: &'static [(&'static str, &'static str)],
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let rows = rows.iter().map(move |(what, who)| {
        Stack::horizontal()
            .children((
                Label::new(*what).style(|s| {
                    s.width(190.0)
                        .flex_shrink(0.0f32)
                        .font_size(theme::TYPE_BODY)
                }),
                widgets::wrapping_label(move || (*who).to_owned(), pal)
                    .style(|s| s.flex_basis(220.0).flex_grow(1.0f32)),
            ))
            .style(|s| {
                s.width_full()
                    .column_gap(12.0)
                    .row_gap(2.0)
                    .flex_wrap(FlexWrap::Wrap)
            })
    });
    Stack::vertical().children((
        widgets::section_label(title, pal),
        Stack::vertical()
            .children(rows)
            .style(|s| s.width_full().row_gap(8.0)),
    ))
}

#[cfg(test)]
mod tests {
    use floem::kurbo::Point;
    use floem::prelude::*;

    use crate::app_core::about::{NAMES, WALLETS};
    use crate::app_core::settings::Screen;
    use crate::floem_ui::harness::{DEFAULT_SIZE, TestApp};

    #[test]
    fn the_page_shows_every_way_to_help() {
        let mut app = TestApp::open();
        app.click("About");
        assert_eq!(app.state.screen.get_untracked(), Screen::About);
        for text in [
            "Buy a coffee on Ko-fi",
            "Join on Patreon",
            "Source code on GitHub",
            "Become a sponsor",
        ] {
            assert!(app.offers(text), "{text}");
        }
        for (name, meaning) in NAMES {
            assert!(app.shows(name) && app.shows(meaning), "{name}");
        }
        let page = Point::new(DEFAULT_SIZE.0 * 0.6, DEFAULT_SIZE.1 * 0.5);
        for wallet in &WALLETS {
            app.scroll_to(page, &wallet.lines());
        }
    }

    #[test]
    fn a_low_window_reaches_the_page_through_the_options() {
        let low = (DEFAULT_SIZE.0, 560.0);
        let mut app = TestApp::open_with(low, |_, _| {});
        app.click("Options");
        app.click("About Mujrim");
        assert_eq!(app.state.screen.get_untracked(), Screen::About);
        assert!(!app.state.show_options.get_untracked());
    }
}
