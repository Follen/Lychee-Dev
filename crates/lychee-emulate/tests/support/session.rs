use lychee_emulate::EmulateSession;

pub trait SessionAssertions {
    fn assert_lua(&mut self, lua: &str, expected: &str);
}

impl SessionAssertions for EmulateSession {
    #[track_caller]
    fn assert_lua(&mut self, lua: &str, expected: &str) {
        assert_eq!(self.eval_addon_lua(lua).unwrap(), expected, "{lua}");
    }
}
