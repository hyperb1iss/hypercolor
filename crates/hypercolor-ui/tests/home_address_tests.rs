use hypercolor_types::api::effects::{RefusedHomeAddress, WebViewportHomeAddresses};
use hypercolor_types::home_address::HomeAddress;
use hypercolor_ui::network_access::{
    AnswerFrom, HomeAddressNotice, home_address_notices, viewport_site,
};

fn address(text: &str) -> HomeAddress {
    text.parse().expect("address")
}

#[test]
fn the_question_names_the_address_and_what_allowing_it_means() {
    let asking = HomeAddressNotice::Asking(address("homeassistant.lan:8123"));
    assert_eq!(
        asking.message(AnswerFrom::Here),
        "homeassistant.lan:8123 is on your home network. If you allow it, any page at that \
         address can be shown on your lights and seen by anyone who can control them."
    );
    for (answer, ending) in [
        (AnswerFrom::App, "Allow it from the Hypercolor app."),
        (
            AnswerFrom::Installation,
            "Allow it on the installation itself.",
        ),
    ] {
        let message = asking.message(answer);
        assert!(message.ends_with(ending), "{message}");
    }
}

#[test]
fn the_refused_address_comes_before_the_allowed_ones() {
    let addresses = WebViewportHomeAddresses {
        allowed: vec![address("nas.lan:80"), address("nas.lan:5000")],
        refused: Some(RefusedHomeAddress {
            address: address("nas.lan:443"),
            can_allow: true,
        }),
    };
    assert_eq!(
        home_address_notices(&addresses),
        [
            HomeAddressNotice::Asking(address("nas.lan:443")),
            HomeAddressNotice::Allowed(address("nas.lan:80")),
            HomeAddressNotice::Allowed(address("nas.lan:5000")),
        ]
    );
}

#[test]
fn hypercolors_own_address_is_never_a_question() {
    let addresses = WebViewportHomeAddresses {
        allowed: Vec::new(),
        refused: Some(RefusedHomeAddress {
            address: address("localhost:9420"),
            can_allow: false,
        }),
    };
    let notices = home_address_notices(&addresses);
    assert_eq!(
        notices,
        [HomeAddressNotice::OwnApi(address("localhost:9420"))]
    );
    assert_eq!(
        notices[0].message(AnswerFrom::Installation),
        "localhost:9420 belongs to Hypercolor itself, so it can't be shown here."
    );
}

#[test]
fn an_older_answer_is_not_shown_for_hypercolors_own_address() {
    let own = address("desktop.lan:8123");
    let addresses = WebViewportHomeAddresses {
        allowed: vec![own.clone(), address("desktop.lan:3000")],
        refused: Some(RefusedHomeAddress {
            address: own.clone(),
            can_allow: false,
        }),
    };
    assert_eq!(
        home_address_notices(&addresses),
        [
            HomeAddressNotice::OwnApi(own),
            HomeAddressNotice::Allowed(address("desktop.lan:3000")),
        ]
    );
}

#[test]
fn a_refused_viewport_says_what_to_do_about_it() {
    let nas = address("nas.lan:5000");
    assert_eq!(
        HomeAddressNotice::Asking(nas.clone()).problem().as_deref(),
        Some(" can't show nas.lan:5000 until you allow it. The question is under its URL.")
    );
    assert_eq!(
        HomeAddressNotice::OwnApi(address("localhost:9420"))
            .problem()
            .as_deref(),
        Some(
            " can't show localhost:9420, which belongs to Hypercolor itself. Give it another URL."
        )
    );
    assert_eq!(HomeAddressNotice::Allowed(nas).problem(), None);
}

#[test]
fn only_the_site_of_a_url_leaves_the_page() {
    for (url, site) in [
        (
            "http://nas.lan:5000/photos?token=secret#top",
            "http://nas.lan:5000",
        ),
        ("https://user:secret@nas.lan/a@b", "https://nas.lan"),
        (" nas.lan:5000/photos ", "nas.lan:5000"),
        ("nas.lan?key=secret", "nas.lan"),
        ("http://[fd00::1]:80/x", "http://[fd00::1]:80"),
        ("http:///nowhere", ""),
        ("", ""),
    ] {
        assert_eq!(viewport_site(url), site, "{url}");
    }
}
