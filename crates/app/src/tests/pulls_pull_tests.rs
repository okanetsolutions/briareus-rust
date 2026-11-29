//! Port of tests/the pull request screen cases of app_pulls_tests.c. TODO(pulls): port.

/// The header, sidebar and conversation layouts on their own (pull_header.rs, pull_sidebar.rs, pull_conversation.rs):
/// what test_pull_tabs_keep_destinations_and_summary asserts of the sidebar's checks, and the Conversation tab's own
/// states, laid out without the rest of the screen.
mod pullview {
    use crate::doc::Doc;
    use crate::screens::pulls::internal::{CONV_FEEDS, Col, CountsData, PullScreen};
    use crate::screens::pulls::pull_badges::col_make;
    use crate::screens::pulls::{pull_conversation, pull_detail_new, pull_sidebar};
    use crate::testing::{ScreenFixture, find};
    use briareus_core::json::Json;
    use briareus_core::models::{Project, Route};

    fn routes(list: &[(&str, &str)]) -> Vec<Route> {
        list.iter().map(|(m, p)| Route { method: m.to_string(), path: p.to_string(), access: "read".to_string() }).collect()
    }

    fn project() -> Project {
        Project { repo: "o/r".to_string(), ..Default::default() }
    }

    /// Lays one part of a pull request screen out into a fresh 1000-wide document, after `setup`.
    fn lay(setup: impl FnOnce(&mut PullScreen), part: fn(&mut PullScreen, &crate::screens::Cx, &mut Doc, Col)) -> Doc {
        crate::theme::theme_init();
        let screen = pull_detail_new(&project(), 1, None, None);
        let mut doc = Doc::new();
        doc.begin(1000);
        screen
            .with_as::<PullScreen, _>(|s, cx| {
                setup(s);
                part(s, cx, &mut doc, col_make(0, 1000));
            })
            .expect("the screen is not busy");
        doc.end();
        doc
    }

    #[test]
    fn sidebar_checks_are_counts_only() {
        let _f = ScreenFixture::new(routes(&[("GET", "/pulls/{pr}")]));
        let doc = lay(
            |s| {
                s.pr = Json::parse_str(
                    "{\"number\":1,\"state\":\"open\",\"checks\":{\"passed\":3,\"pending\":2,\"failed\":1,\"runs\":[{\"name\":\"CI\"}]}}",
                )
                .unwrap();
            },
            pull_sidebar::layout_sidebar,
        );
        let counts: Vec<_> = doc.items.iter().filter(|i| i.data.as_ref().is_some_and(|d| d.is::<CountsData>())).collect();
        assert_eq!(counts.len(), 1);
        let cd = counts[0].data.as_ref().unwrap().downcast_ref::<CountsData>().unwrap();
        assert_eq!((cd.passed, cd.pending, cd.failed), (3, 2, 1));
        assert_eq!(counts[0].action, 0);
        assert!(!counts[0].hand);
        assert!(find(&doc, "Checks").is_some());
        assert!(find(&doc, "Reviewers").is_some() && find(&doc, "No reviews").is_some());
        // Without the board's row there are no assignees or labels to show.
        assert!(find(&doc, "Assignees").is_none() && find(&doc, "Labels").is_none());
    }

    #[test]
    fn sidebar_without_checks_says_so() {
        let _f = ScreenFixture::new(routes(&[("GET", "/pulls/{pr}")]));
        let doc = lay(|s| s.pr = Json::parse_str("{\"number\":1,\"checks\":{\"runs\":[]}}").unwrap(), pull_sidebar::layout_sidebar);
        assert!(find(&doc, "No checks reported").is_some());
        assert!(!doc.items.iter().any(|i| i.data.as_ref().is_some_and(|d| d.is::<CountsData>())));
        // Unread, the pull request has no checks or reviewers section at all.
        let doc = lay(|_| {}, pull_sidebar::layout_sidebar);
        assert!(find(&doc, "Checks").is_none() && find(&doc, "Reviewers").is_none());
    }

    #[test]
    fn conversation_waits_for_every_list_then_says_when_empty() {
        let _f = ScreenFixture::new(routes(&[("GET", "/pulls/{pr}/comments"), ("GET", "/pulls/{pr}/reviews")]));
        let doc = lay(|_| {}, pull_conversation::layout_conversation);
        assert!(find(&doc, "Loading the conversation\u{2026}").is_some());
        let doc = lay(
            |s| {
                for feed in s.conv.iter_mut() {
                    feed.read = true;
                    feed.items = Some(Json::array());
                }
                assert_eq!(s.conv.len(), CONV_FEEDS);
                s.conv[0].error = Some("Comments refused".to_string());
            },
            pull_conversation::layout_conversation,
        );
        assert!(find(&doc, "Loading the conversation\u{2026}").is_none());
        assert!(find(&doc, "Comments refused").is_some());
        assert!(find(&doc, "No comments yet").is_some());
    }

    #[test]
    fn description_loads_then_falls_back_to_no_description() {
        let _f = ScreenFixture::new(routes(&[("GET", "/pulls/{pr}/description")]));
        let doc = lay(|_| {}, pull_conversation::layout_description);
        assert!(find(&doc, "Loading the description\u{2026}").is_some());
        let doc = lay(|s| s.pr = Json::parse_str("{\"number\":1,\"body\":\"  \"}").unwrap(), pull_conversation::layout_description);
        assert!(find(&doc, "No description provided.").is_some());
    }
}
