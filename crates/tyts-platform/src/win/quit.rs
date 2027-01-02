//! Windows has no menu of a program that would end it.

pub fn on_quit(_asked: impl Fn() + 'static) -> bool {
    true
}
