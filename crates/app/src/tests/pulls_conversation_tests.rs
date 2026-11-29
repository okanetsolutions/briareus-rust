//! The pull request cases of tests/app_conversation_tests.c: there are none to port here. Its two cases drive the
//! conversation screen (screen_conversation*.c, the convo family's): deleted_review_stops_polling_preserves_pr_navigation`n//! asserts on ConversationScreen's state and its header's Pull request button (MENU_PULL), not on the pull request screen,
//! and ackground_poll_lifecycle on its transcript. They are ported with the conversation screen.
