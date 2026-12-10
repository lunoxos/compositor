    use super::preferred_clipboard_mime;

    #[test]
    fn prefers_utf8_text_then_falls_back_to_any_type() {
        let mime_types = vec![
            "image/png".to_owned(),
            "text/plain;charset=utf-8".to_owned(),
        ];
        assert_eq!(
            preferred_clipboard_mime(&mime_types).as_deref(),
            Some("text/plain;charset=utf-8")
        );

        let mime_types = vec!["application/x-custom".to_owned()];
        assert_eq!(
            preferred_clipboard_mime(&mime_types).as_deref(),
            Some("application/x-custom")
        );
        assert_eq!(preferred_clipboard_mime(&[]), None);
    }

    #[test]
    fn matches_mime_types_case_insensitively() {
        let mime_types = vec!["TEXT/PLAIN".to_owned()];
        assert_eq!(
            preferred_clipboard_mime(&mime_types).as_deref(),
            Some("TEXT/PLAIN")
        );
    }
