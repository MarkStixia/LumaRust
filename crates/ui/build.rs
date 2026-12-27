fn main() {
    // settings.slint — единственный корень компиляции: в нём определены оба окна
    // (Flyout + Settings) и общие компоненты, поэтому include_modules!() даёт оба.
    slint_build::compile("ui/settings.slint").unwrap();
}
