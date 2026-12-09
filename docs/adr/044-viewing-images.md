# ADR-044: viewing a received image on the desktop and Android, on a tap

Status: **accepted** (owner, 2026-11-24). Русская версия: [044-viewing-images.ru.md](044-viewing-images.ru.md). **Changes rule 9** and the "Showing images" entry rejected in [ADR-017](017-documents.md).

## Context

The owner asked (2026-11-24) to look at a received picture inside the app, full size, as Telegram does, on the desktop and Android. The terminal is left out.

ADR-017 rejected showing images: **image decoders are a classic attack surface**. Zero-click attacks on messengers came through them (the libwebp bug CVE-2023-4863; FORCEDENTRY through an image parser). Anyone who can message you can feed your decoder. Earlier the same day the owner turned down image previews for that reason.

This ADR allows viewing under conditions that remove the zero-click part and keep the decoder out of native code.

## Decision

### 1. Only on a tap, only a document already here

- A received document that is **whole and still held** (not saved or discarded, ADR-017 and ADR-043) gets a **View** button if its first bytes are a PNG, JPEG, GIF or WebP signature. That check reads a few bytes and decodes nothing. The file name is ignored.
- Nothing is decoded until the person taps **View**. No thumbnails in the chat, no previews in notifications, no decoding on arrival, no auto-play.
- Only from accepted contacts, in chats and groups. A pending request or a blocked contact cannot get there anyway (ADR-017, section 5).
- Our own sent files are not viewable: the app does not keep their bytes after sending.
- Once the document is saved or discarded, its bytes are gone from termchat.app and View goes with them. The saved file lives outside the app, as before.

### 2. One decoder, in Rust, in the engine

- Decoding happens in `engine` with the **`image` crate** (PNG, JPEG, GIF, WebP only), on the desktop **and on Android**: the app passes the bytes through FFI and gets pixels back. Android's `BitmapFactory` and `ImageDecoder` are **not used**: they are the native code those attacks went through.
- Limits, checked before and during the decode (`image::Limits`):
  - input up to 25 MiB (the document limit);
  - at most 8 192 pixels per side and 40 megapixels;
  - at most 256 MiB allocated by the decoder.
- An image over a limit, or one that fails to decode, shows "this image cannot be shown"; the document stays savable.
- GIF: the first frame only, no animation. EXIF orientation is applied, so phone photos are upright; nothing else from EXIF is read or shown.
- The result is scaled down to at most 2 560 pixels on the longest side before it reaches the app. That is enough for any screen and keeps the memory a phone needs bounded.
- Decoding runs off the interface thread (a worker thread on the desktop, a background coroutine on Android), so a slow image cannot freeze the app.

### 3. The viewer

- **Desktop:** a window over the chat, the image fitted to it; zoom with the wheel or the trackpad, drag to move, Esc closes. Buttons: Save…, Close.
- **Android:** a full-screen view; pinch to zoom, drag to move, back closes. Buttons: Save, Close. The app's screenshot block (`FLAG_SECURE`) covers it.
- Pixels live only in memory while the viewer is open. They are never written to disk, a cache or the clipboard. On the desktop the buffer is wiped when the viewer closes. On Android the bitmap is recycled on close; until the garbage collector reuses that memory the pixels may stay in RAM.

### 4. Settings

None. The View button is the decision, made per image.

### 5. Rule 9 becomes

"Text, and documents as opaque bytes (ADR-017). On the desktop and Android a received image may be viewed on an explicit tap, decoded only by the engine's Rust decoder with limits (ADR-044). No previews, thumbnails, auto-opening, link previews or message formatting."

## Amendment 1 (Accepted): bound the Android decode peak and remove avoidable copies

Status: **accepted by the owner on 2026-12-09 with two changes**: three Android tiers instead of two, with high-memory phones keeping 40 megapixels; and the engine hands Android premultiplied pixels so the bitmap can take them without the `IntArray` copy.

### Measurement

Phase-1 test setup, not a promise about every phone: macOS host, Rust 1.99, `image` 0.25.10 with `zune-jpeg` 0.5.15, `png` 0.18.1, `image-webp` 0.2.4 and `gif` 0.14.2; Android 37 emulator (`sdk_gphone64_arm64`) reporting 3.82 GiB RAM, local relay through `adb reverse`. The Android files had the same 7 300 × 5 470 pixel dimensions but were highly compressible flat images (27–230 KiB), because they had to be pushed through the command-line client's small-file path. The host files were noisy files of the same dimensions and therefore included up to 21.78 MiB of encoded input. RSS samples came from `/proc/<pid>/status` because a `dumpsys meminfo` call takes longer than the transient decode peak.

| image | encoded input | engine allocation peak on the host | emulator process RSS peak | increase over pre-tap RSS |
|---|---:|---:|---:|---:|
| PNG with alpha, 39.931 MP | 11.25 MiB host / 0.16 MiB Android | 182.3 MiB (+171.1 over baseline) | 365.9 MiB | +172.2 MiB |
| JPEG, 39.931 MP | 5.54 MiB host / 0.22 MiB Android | 133.8 MiB (+128.3) | 361.8 MiB | +130.5 MiB |
| WebP, 39.931 MP | 2.93 MiB host / 0.07 MiB Android | 188.6 MiB (+185.7) | 367.7 MiB | +173.2 MiB |
| GIF first frame, 39.931 MP | 21.78 MiB host / 0.03 MiB Android | 212.2 MiB (+190.4) | 423.1 MiB | +189.9 MiB |
| JPEG, 12 MP | 1.79 MiB host / 0.07 MiB Android | 50.2 MiB (+48.4) | 289.8 MiB | +59.6 MiB |

The absolute emulator numbers include a large baseline retained by ART and the allocator (about 190–229 MiB before a tap), so the increases are the useful comparison. They match the engine measurements: the peak is dominated by decoding the whole source image before scaling, not by the already integer-only `thumbnail()` step.

A slower `dumpsys meminfo` sample with the PNG viewer open showed Java Heap 46.7 MiB versus an 8.4 MiB baseline (+38.3 MiB), Native Heap 38.8 MiB versus 17.0 MiB (+21.8 MiB), and 19.2 MiB allocated for the final bitmap. This captures the copies that remain while the viewer is open; it cannot capture the sub-second native allocation peak of the decoder itself.

### Variants considered

- **A. Lower the Android pixel limit.** Small change: make the pixel limit a decode parameter and let Android choose it from `ActivityManager.isLowRamDevice()` or `MemoryInfo.totalMem`. It is the only simple variant that puts a hard bound on the source-pixel-dependent decode. The cost is real: a 48/50 MP phone photo above the Android limit will not open in the Android viewer even though the same document can still be saved and viewed on a desktop within the 40 MP limit.
- **B. Decode at reduced size.** Ideal in principle, but not uniform across the formats we allow. `zune-jpeg` 0.5.15 has internal fast IDCT paths but exposes no public 1/2, 1/4 or 1/8 scaled-decode option, and `image` exposes no such generic control. `png` 0.18 exposes row-level decoding that could feed a custom scaler for non-interlaced files, but Adam7 interlacing needs a separate correct implementation. `image-webp` 0.2.4 exposes whole-image decoding, and `gif` 0.14.2 exposes streaming pieces but correct first-frame composition and scaling are still format-specific work. This is a large amount of security-sensitive parser-adjacent code and still leaves different worst cases by format.
- **C. Remove copies after the engine.** Worth doing: the final ≤2560-long-side RGBA image is about 19.6 MiB for the measured 7 300 × 5 470 input, yet it can exist as the engine buffer, an explicit FFI copy, the UniFFI serialization buffer, a Kotlin `ByteArray`, a Kotlin `IntArray`, and the bitmap. Moving the engine vector instead of `to_vec()`, and filling an `ARGB_8888` bitmap with `copyPixelsFromBuffer` instead of the intermediate `IntArray`, should remove about two transient copies (about 39 MiB at this size) without changing the user interface. UniFFI record serialization still copies the bytes once. `copyPixelsFromBuffer` copies bytes as they are and expects premultiplied alpha, while the engine returns unpremultiplied RGBA (`createBitmap(IntArray, …)` converts today); a bitmap marked not premultiplied cannot be drawn on a `Canvas`. So this part needs the engine to premultiply for Android. This reduces the peak but cannot solve S8 alone because the full decode remains proportional to source pixels.
- **D. Separate sandboxed decoder process.** It would isolate memory pressure and some decoder risk, but it is platform-specific, still has to move the decoded bitmap into the app, and was already rejected as heavy. It is not the simplest bounded fix.

### Decision

Adopt **A together with C**.

1. `engine::picture::decode` gains an explicit pixel limit rather than baking one global value into the decode policy. `prepare_ai` keeps its own stricter limits.
2. Android picks the limit from `ActivityManager.isLowRamDevice()` and `MemoryInfo.totalMem`: **16 megapixels** on a low-RAM device or below 3 GiB, **24 megapixels** below 6 GiB, and **40 megapixels**, the desktop's limit, otherwise. The desktop keeps **40 megapixels**. The existing side limit (8 192), input limit (25 MiB), decoder allocation limit (256 MiB), output limit (2 560 long side), signature check and first-frame-only GIF rule remain unchanged.
3. Remove the avoidable final-image copies described in C where this does not weaken wiping or require unsafe code: the FFI moves the engine's vector instead of `to_vec()`, and for Android the engine premultiplies alpha into the RGBA bytes, so Kotlin fills the bitmap with `copyPixelsFromBuffer` and drops the `IntArray`. The desktop keeps unpremultiplied pixels. The required bitmap copy remains.
4. An image above the Android limit, or one that fails to decode, still shows only “this image cannot be shown”. The document itself remains intact and savable. There is still no thumbnail, preview, auto-open, system decoder, `BitmapFactory` or `ImageDecoder`.
5. Honest cost: on phones below 6 GiB a photo above 24 MP (or 16 MP on the weakest ones) no longer opens in the Android viewer; it stays savable, and the desktop viewer still accepts up to 40 MP. A 48/50 MP photo was above the 40 MP limit before and still opens nowhere. The tier is chosen from total memory, not free memory, so a phone short on free memory at the moment can still be killed by the system on a large image; the lower tiers make that less likely, not impossible.

The implementation-notes sentence “the full-size buffer the decoder makes before scaling … [is] freed but not overwritten” **remains in force** for every admitted image: A lowers the size of that buffer on Android but does not eliminate it, and C only removes some later copies. UniFFI and Kotlin copies are ordinary managed/native memory and are not guaranteed to be overwritten before reuse. On the desktop the final engine pixel buffer is still wiped when dropped. On Android the engine now hands that buffer to UniFFI instead of a `to_vec()` copy of it, so it is freed but not wiped, exactly as the copy was: the number of unwiped copies does not grow.

After implementation the same five-image measurement was repeated on an Android 35 emulator whose kernel honestly reported **2.41 GiB RAM** (`MemTotal` 2 531 992 KiB), so the viewer chose the 16 MP tier. RSS was sampled the same way. The four 39.931 MP images were refused before decode with “this image cannot be shown” and remained savable; the 12 MP JPEG still decoded and displayed.

| image | before: RSS increase | after: RSS increase | after: peak RSS |
|---|---:|---:|---:|
| PNG with alpha, 39.931 MP | +172.2 MiB | +1.0 MiB | 242.1 MiB |
| JPEG, 39.931 MP | +130.5 MiB | +0.1 MiB | 221.5 MiB |
| WebP, 39.931 MP | +173.2 MiB | +0.9 MiB | 218.4 MiB |
| GIF first frame, 39.931 MP | +189.9 MiB | +0.9 MiB | 219.6 MiB |
| JPEG, 12 MP | +59.6 MiB | +49.3 MiB | 265.8 MiB |

The 12 MP comparison isolates copy removal on an admitted image: about 10 MiB lower peak growth, while the full-source decode remains dominant. A 1 MP transparent test PNG with semi-transparent red and green shapes showed correct premultiplied compositing on the black viewer background, without light or dark edges; its Save action wrote the unchanged file to Downloads.

## Consequences and honest limits

- **One-click, not zero-click.** A hostile image still reaches the decoder if you tap View. The decoder is memory-safe Rust, which rules out the buffer overflows behind the attacks above, but its dependencies contain some `unsafe` code and a bug there cannot be excluded. `cargo deny` and `cargo vet` cover them, and our own fuzz target runs the decode function with its limits.
- **Denial of service** is bounded by the limits: an image built to need too much memory or too many pixels is refused, not decoded.
- **On screen.** Whoever looks at the screen sees the picture.
- **No new metadata** for the relay: viewing happens on the device.
- **The terminal** shows no images.

## Rejected

- **System decoders** (`BitmapFactory`, `ImageDecoder`, the desktop OS): native code, the path of known zero-click attacks.
- **Thumbnails or previews in the chat**: decoding without a tap; turned down by the owner on 2026-11-24.
- **Decoding in a separate sandboxed process**: platform-specific and heavy; the Rust decoder with limits covers the main risk. Can be added later if the decoder's track record calls for it.
- **Animated GIF and video**: more decoder, more surface, little gain.
- **A setting to turn viewing on**: the per-image tap is already an explicit choice; a setting adds no protection.

## Implementation notes (2026-11-24)

- Only the final, scaled pixels are wiped when dropped. The full-size buffer the decoder makes before scaling, and the texture on the desktop's GPU, are freed but not overwritten.
- `image` was already in the desktop app through eframe; it is new for the engine, so for Android and the terminal binary. `cargo vet` needed exemptions for `color_quant`, `gif` and `image-webp`.

## Dependencies

- **`image`**, default features off, `png`, `jpeg`, `gif`, `webp` only, in `engine`. Justified in the commit, checked with `cargo deny` and `cargo vet`.
- A fuzz target for the decode function with its limits.
