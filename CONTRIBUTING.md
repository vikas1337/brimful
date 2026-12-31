# Contributing to Brimful

Thank you for helping. You don't have to write code: a report from a phone we haven't tried is worth just as much.

## Tell us how it went

Brimful has been used with one real iPhone so far, never with a real Android phone, and the Mac version has only met automatic tests. If you try another phone, [open an issue](https://github.com/vikas1337/brimful/issues/new/choose), also when everything worked. These help most:

- the phone, its system version and its browser
- your Windows or macOS version, and whether the computer is on Wi-Fi or a cable
- what you sent, how big it was, and the speed Brimful showed

Found a way to get in, or out of the folder? Please don't open an issue. [SECURITY.md](SECURITY.md) says where to send it.

## Change something

You need Windows or a Mac, and [Rust](https://rustup.rs) with Microsoft's C++ build tools or Apple's command line tools. There is nothing else to install, and no build step for the page.

```
cargo run
cargo test
```

Quit an installed Brimful from the tray or menu bar first, because a second one only brings the first to the front. `cargo run` reads the page from the `web` folder, so edit it and reload. The README lists [what each file does](README.md#build-it-yourself).

For anything bigger than a fix, open an issue first, so that you don't build something that won't fit.

## What fits

- **No app, account or cloud.** The phone needs a browser and nothing else.
- **No contact with the internet.** That includes update checks and statistics.
- **Fast.** If you touch the path of the bytes, measure before and after, and put both numbers in the pull request.
- **Small.** Prefer what Rust, the system or the browser already has over a new dependency.
- **Works for everyone.** Check new screens at 320 pixels wide, in light and dark, with the keyboard, and with reduced motion.
- **Plain words.** Texts in the program say what happens and what to do next.

## Pull requests

- One change each, with a sentence on why.
- `cargo test` passes. New logic brings a test.
- Say what you tried it on. "Only in a desktop browser" is a fine answer.

Be kind and patient with each other. Contributions come under the [MIT licence](LICENSE), like the rest of Brimful.
