    use super::*;

    #[test]
    fn palette_separates_callables_from_types() {
        let (callable_fill, _) = palette("function");
        let (type_fill, _) = palette("struct");
        let (fallback, _) = palette("something_new");
        assert_ne!(callable_fill, type_fill);
        assert_eq!(fallback, DEFAULT_FILL);
    }

    #[test]
    fn palette_matches_on_substrings() {
        assert_eq!(palette("instance_method").0, palette("function").0);
        assert_eq!(palette("TypeAlias").0, palette("struct").0);
        assert_eq!(palette("module").0, palette("file").0);
    }
