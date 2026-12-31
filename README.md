# Brimful

**Pour files between your PC or Mac and any phone.**

[Website](https://brimful.vikashegde.xyz) · [Download](../../releases/latest) · [Film](https://brimful.vikashegde.xyz/#film) · [How fast?](#how-fast-is-it) · [Contributing](CONTRIBUTING.md) · [MIT licence](LICENSE)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/pour-dark.webp">
  <img src="docs/pour-light.webp" alt="An iPhone sends photos to a PC. The PC's window fills up with orange liquid while the phone runs dry.">
</picture>

Brimful is one small program for Windows and macOS. It opens a page on your computer, and your phone opens the same page by pointing its camera at a code. Whatever you put in on one side comes out on the other: photos, videos, whole folders, links. The phone needs no app. There is no account, and nothing leaves your network.

> **This is version 0.9.** So far it has been used on one Windows 11 laptop with one real iPhone, and tested with the browser engines of Safari and Edge playing more phones. The Mac version is new: it passes its tests on a real Mac at GitHub, but no person has used it yet. A real Android phone comes next. If yours does something odd, please [tell us](../../issues/new/choose).

## Start on Windows

1. Download [brimful.exe](../../releases/latest) and open it. It isn't signed yet, so Windows may hold it back: choose **More info**, then **Run anyway**.
2. Click **Allow phones**. Windows asks for permission, just this once, so that devices on your network can reach the program.
3. Point your phone's camera at the code and open the link. The phone has to be on the same Wi-Fi as the PC.

## Start on a Mac

You need macOS 13 or newer. It runs on Macs with Apple's chips and with Intel's.

1. Download [Brimful.dmg](../../releases/latest), open it, and drag Brimful into **Applications**.
2. Open it from there. It isn't signed with a paid Apple certificate, so macOS refuses at first. Go to **System Settings › Privacy & Security**, scroll down, and choose **Open Anyway**. That's needed just once.
3. If the Mac asks whether Brimful may accept connections or use your Downloads folder, choose **Allow**. Then point your phone's camera at the code.

On both, the phone stays paired. Next time, open the page again from its history or bookmarks.

![Three phone screens: sending photos, photos from the PC waiting to be saved, and one photo shown large](docs/phones.png)

## What it does

- **Both ways, and from phone to phone.** With several devices around, tap the one you mean.
- **Originals.** Brimful never compresses or resizes anything. Files arrive with their names and folders.
- **Goes on after interruptions.** Lost the Wi-Fi, reloaded the page, phone fell asleep? Only the missing part is sent again.
- **Text and links.** Type or paste them on one side, copy or open them on the other.
- **At home in Windows.** Drop files on a glass, paste a screenshot, or use **Send to** in Explorer (switch it on in the settings).
- **At home on a Mac.** Drop files on Brimful in the Dock, or right-click them in Finder and choose **Services › Send with Brimful**. Close the window, and it stays in the menu bar.
- **No Wi-Fi around?** A Windows PC can make its own for the phone. macOS doesn't let programs do that.

## Tips for phones

- **iPhone, straight into Photos.** When you save photos for the first time, Brimful offers you a private connection, because Safari only lets encrypted pages save to Photos. Your PC makes the certificate itself, so Safari warns you once.
- **iPhone, from any app.** The settings on the phone explain how to put Brimful into the Share menu with a Shortcut.
- **iPhone, videos.** From the photo library, an iPhone converts every video before Safari gets it. That can take minutes, and nothing shows that it's working. To skip it, tap **Options** (or **···**) in the photo picker and set **Format** to **Current**. Or save the video to Files and choose it there. The phone's page says so under the send button, and **See how** explains both.
- **iPhone, HEIC or JPEG.** The same setting decides about photos: **Automatic** sends JPEGs, **Current** the original HEIC files.
- **Originals that won't play in Windows.** iPhones film in HEVC, and Windows has no decoder for it unless you add one. The free [VLC](https://www.videolan.org/vlc/) player brings its own. Or have the iPhone film in a format every PC knows: **Settings › Camera › Formats › Most Compatible**.
- **Keep the page open while something moves.** Phones pause pages in the background. Brimful keeps the screen on meanwhile, and goes on where it stopped if you leave anyway.

## How fast is it?

As fast as your Wi-Fi and your disk. This is what the program manages with no Wi-Fi in between, on a laptop from 2019 (Core i5-10210U, SSD, Windows 11):

| | 200 MB | 600 MB | 2 GB |
|---|---|---|---|
| Phone to PC, until it's on the disk | 34–56 MB/s | 54–65 MB/s | 63 MB/s |
| PC to phone, first time (read from the disk) | 304 MB/s* | 98 MB/s | 63 MB/s |
| PC to phone, again (Windows still has it in memory) | 288–993 MB/s | 451–688 MB/s | 469–884 MB/s |

<sub>* Probably still in memory as well. Version 0.9.3, measured on 31 December 2026 with random data. Phone to PC: Edge played the phone on the same laptop, so it shared the processor and the disk; 5, 4 and 1 runs. PC to phone: one plain download with curl; 7, 6 and 3 runs.</sub>

For comparison, 60 MB/s is about 480 Mbit/s. In these runs, the program needed less than 30 MB of memory, even for the 2 GB file.

**Not measured yet:** a real phone over Wi-Fi. That number depends mostly on your router and phone. If you have one, [please send it](../../issues/new/choose).

What makes it quick:

- The page sends four pieces of 8 MB at once, so one slow answer doesn't hold up the rest.
- Pieces go straight to their place in the file. Nothing is collected in memory or copied together afterwards.
- Files are never compressed, resized or sent through a server elsewhere.

If it feels slow, connect the PC to the router with a cable. When both are on Wi-Fi, every byte flies twice: from the phone to the router, and from there to the PC.

## Is it safe?

- A phone gets in by scanning the code, or by typing six digits while your PC shows them. Each code works once, and you can remove a phone whenever you like.
- Names can't lead out of the folder you chose. Received files are marked as coming from another computer, so Windows and macOS check programs before they run them.
- Brimful never contacts the internet. It doesn't collect statistics or look for updates.
- **Traffic isn't encrypted unless you ask for it.** Inside your own Wi-Fi that is usually fine, but someone who can listen in could read along. In hotels and cafés, switch to the private page in the settings on the phone, or let the PC make its own Wi-Fi.

## Why not something else?

- [NekoDrop](https://github.com/zheznanohana/nekodrop) speaks AirDrop itself, so your PC shows up in the iPhone's own share sheet. A web page can't do that. In return it has to drive the Wi-Fi card directly, which takes a supported card, administrator rights and a system service.
- [LocalSend](https://localsend.org) runs on nearly everything and always encrypts, but every device needs its app.
- Brimful is for everyone who would rather not install anything on the phone, or whose Wi-Fi card isn't supported.

## Build it yourself

You need [Rust](https://rustup.rs), with Microsoft's C++ build tools on Windows or Apple's command line tools on a Mac.

```
cargo build --release
cargo test
```

The program ends up in `target\release\brimful.exe`. On a Mac, `sh mac/build.sh` makes `target/Brimful.app` and a disk image. The page is plain HTML, CSS and JavaScript, and a debug build (`cargo run`) reads it from the `web` folder: change something, reload, done.

| | |
|---|---|
| `src/app.rs` | who is paired, what moves, what has arrived |
| `src/web.rs` | the server: the page, a small JSON API, the byte streams |
| `src/win.rs` | tray icon, notifications, firewall, hotspot, Explorer |
| `src/mac.rs` | the same for macOS: window, menu bar icon, notifications, Finder |
| `src/zip.rs` | ZIP files, written while they are downloaded |
| `web/app.js` | the page |
| `web/liquid.js` | the water |
| `site` | the website |

A transfer is one long stream of bytes, all its files back to back. The page cuts it into pieces of 8 MB and sends four at a time. The program writes each piece where it belongs and remembers what it has, so continuing only means asking what is missing.

## Help out

The most useful thing right now is a report from a phone Brimful hasn't met, above all an Android one. [CONTRIBUTING.md](CONTRIBUTING.md) says what to write down, how to change the code, and what fits. Security holes go [here](SECURITY.md), not into a public issue.

## Remove it

**On a Mac:** switch off **Open at login** if you use it, and quit. Then delete Brimful from Applications and the folder `~/Library/Application Support/Brimful`.

**On Windows:** Switch off **Start with Windows** and **Send to** in the settings if you use them, and choose **Quit**. Then delete `brimful.exe` and the folder `%LOCALAPPDATA%\Brimful`. Your received files stay in `Downloads\Brimful`. To take back the permission from step 2, run this as administrator:

```
netsh advfirewall firewall delete rule name=Brimful
```

## Licence

[MIT](LICENSE). The fonts, Shrikhand and Familjen Grotesk, come under the [SIL Open Font License](web/licenses.txt). The Rust packages inside the program and their licences are listed in [THIRD-PARTY.txt](THIRD-PARTY.txt).
