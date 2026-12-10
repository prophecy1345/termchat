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

## Amendment 2 (accepted): an isolated decoder process on Android

Status: **accepted on 2026-12-10 with the owner's changes**. The implementation must use a 20-second client timeout for each decoder call; when it expires the client unbinds so the decoder process is killed and the viewer shows the same fixed error. `minSdk` rises to 27, so Android 8.0/API 26 devices stop receiving updates and no pipe fallback is implemented. The test abort hook and benchmark activity must be debug-only and absent from the release APK. Cold-start measurement must be repeated in a release APK and added below as a supplement, not as a replacement for the prototype numbers.

### Prototype and measurement setup

A throwaway prototype put decoding behind an `exported="false"` service in `android:process=":decoder"` with `android:isolatedProcess="true"`. The service loaded the same Rust library and called a new free UniFFI function `decode_picture(bytes, max_pixels)`, a thin wrapper over `decode_android` that touches no account, engine state, storage or network. Input bytes and output RGBA moved through `SharedMemory`. The client checked `width`, `height` and `width * height * 4 == length` before using the answer. The benchmark activity and the abort hook are test-only. The prototype used a temporary 10-second bind limit for measurement; it is not a production timeout choice.

Measurements were made on the `w11test` emulator: Android API 37, `sdk_gphone64_arm64`, `MemTotal` 4 009 600 KiB (3.82 GiB). The Rust library was built in the release profile; the Android harness was a debuggable APK, so process startup may be slower than in a release APK. Timing starts after the encoded bytes are already in memory and excludes reading the document and drawing the bitmap. The benchmark forced the 40 MP limit, although the production memory tiers would choose 24 MP on this emulator. The 40 MP row is therefore an upper-limit comparison, not the policy this emulator would use.

Memory numbers are `VmRSS` immediately before the decode and `VmHWM`, the kernel's peak-RSS watermark, after it. RSS counts shared zygote, framework and shared-memory pages in every process that maps them. The app and decoder numbers therefore cannot be added as if they were disjoint memory.

Times are milliseconds. “Warm” is the median of the repeated decodes in one process; “service” is the decode time measured inside the service, so sandbox wall time minus service time is the bind/copy/IPC overhead after the first bind. Memory is MiB, before → peak.

| image | direct first / warm | sandbox cold / warm | service warm | direct app memory | sandbox app memory | decoder memory |
|---|---:|---:|---:|---:|---:|---:|
| PNG with alpha, 1.0 MP, 28 KiB, shown 1024×1024 | 1,259 / 91 | 3,110 / 91 | 54 | 190.7 → 220.3 | 193.9 → 221.1 | 161.1 → 196.9 |
| JPEG, 12.0 MP, 19.2 MiB, shown 2560×1920 | 3,468 / 2,121 | 5,092 / 2,126 | 1,800 | 212.2 → 324.4 | 213.8 → 310.1 | 199.8 → 277.9 |
| PNG, 40.0 MP, 1.3 MiB, shown 2560×1600 | 4,127 / 1,774 | 4,827 / 1,940 | 1,742 | 193.6 → 412.1 | 193.3 → 276.3 | 163.4 → 354.0 |
| animated GIF, 3.0 MP first frame, 129 KiB, shown 2000×1500 | 1,480 / 207 | 3,307 / 385 | 246 | 192.9 → 246.6 | 192.6 → 252.9 | 161.1 → 215.5 |

### What the measurements say

- A cold sandboxed decode cost 3,107–5,092 ms in this harness. Subtracting the decode measured inside the service leaves about 2.8–2.9 s for process creation, binding and first-call setup. Starting a fresh process for every image is not a viable design on this emulator.
- Once the service was bound, the overhead around the service decode was 36–326 ms, growing with the input and output copies. For the 1 MP image it was tens of milliseconds; for the 12 MP JPEG it was a few hundred milliseconds in this run. The sandbox is not faster: runs where warm sandbox time is close to direct time mean that the decode dominates, not that IPC is free.
- The 40 MP PNG shows the intended memory split most clearly: the app peak fell from 412.1 MiB in-process to 276.3 MiB with the sandbox, while the decoder process peaked at 354.0 MiB. For JPEG and small images, input/output copies and ART noise hide that split in the app peak. Total device memory use is not reduced; a second process and shared-memory copies can increase it. The gain is fault containment, not memory savings.
- In the comparison mode, direct and sandboxed pixels were byte-identical for the transparent PNG and the animated GIF. JPEG was decoded successfully in both modes but was not included in the byte-equality run. In the abort test the decoder died with signal 6, the application process stayed alive with the same PID, a later decode bound a fresh decoder PID and succeeded. One cold bind in the debug harness once exceeded a first temporary 5-second limit; the measurement limit was then made 10 seconds, so the cold range above is not truncated at 5 seconds.
- These numbers are one emulator, not a phone. They establish the shape and order of the costs; they are not a promise about a release build or hardware.

### Release-APK supplement (2026-12-10)

Phase 2 repeated the cold-start measurement with the production decoder client and service in a release build. The timing APK was built with R8, release-profile Rust code and `debuggable=false`; the benchmark entry point was temporarily present only so it could read its own timings (SHA-256 `b64f0bd10d9ddd3122ebfbe4fe10f8eec4698102dd3ca357e3ffe3cee1e4492f`). The control release APK without the benchmark or abort hook, used for the release-contents checks, is SHA-256 `6e612463cda5161b3ae07256930e12b26bda5b1da78b7ea5f5a0e440066df22e`. Both were signed with the local debug key only for installation on the emulator. The timing artifact therefore is not the byte-identical shipping control APK, but it measures the same release-compiled decoder path.

Every repetition force-stopped the app before the measurement, so the decoder process was gone. Timing starts after the encoded bytes are already in memory, as in the prototype table, and the benchmark again forced the 40 MP limit; the 40 MP row is not the 24 MP policy this emulator would use in the production viewer. One complete warm-up pass of three repetitions per image after installing the timing APK was discarded as a warm-up; it contained first-use effects and noise consistent with one-time ART compilation and optimization, and its coldest JPEG run reached 3,715 ms. The table below is the next three repetitions, so it is a steady-state cold-process measurement, not the first use after an install or update. The first sandbox decode is cold; the next four are warm. Milliseconds:

| image | cold runs | median cold | warm medians of the three runs |
|---|---:|---:|---:|
| PNG with alpha, 1.0 MP, 28 KiB | 138 / 144 / 117 | 138 | 17 / 23 / 18 |
| JPEG, 12.0 MP, 19.2 MiB | 628 / 634 / 607 | 628 | 316 / 306 / 304 |
| PNG, 40.0 MP, 1.3 MiB | 552 / 751 / 578 | 578 | 281 / 305 / 322 |
| animated GIF, 3.0 MP first frame, 129 KiB | 147 / 146 / 155 | 147 | 40 / 53 / 73 |

The median cold call over all twelve repetitions was 354 ms; the range was 117–751 ms. This is much lower than the first debug-harness prototype table and is consistent with debuggable startup inflating that table; it does not replace that table because the hardware, timing method and measurement purpose differ. Warm release times remain dominated by decoding and copies, not by process creation. These are emulator measurements, not physical-device promises.

### What isolation does and does not do

The prototype process was observed as `app.termchat:decoder:app.termchat.DecoderService` with an isolated UID such as `u0_i9017` / UID 99017 and SELinux context `u:r:isolated_app:s0:c512,c768`, distinct from the app's `u0_a232` UID.

Android's `isolated_app` policy gives the process a different UID and does not inherit the app's runtime permissions. It cannot directly open the app's private data, external storage or cache, cannot create network sockets, and can find only a very small set of system services. The app's Keystore entries are not available under that UID. Already open file descriptors passed over Binder are still usable: this is what makes `SharedMemory` work, and it also means the app must never pass a socket or an unrelated file descriptor to the decoder. A socket already passed over IPC may be usable even though creating one is forbidden.

This is not a complete containment proof. A memory-corruption exploit can still try to attack the kernel, Binder, or another interface reachable from `isolated_app`; it can use CPU and memory until Android kills it; it can return malformed pixels or malformed Binder answers; and side channels are out of scope. Android's ordinary zygote seccomp filter applies to app processes, but the isolation here should not be treated as a decoder-specific syscall sandbox. The separate app-zygote UID/GID filter exists only when the app-zygote mechanism is used.

### Required shape if accepted

1. Only received-image viewing moves to the service. Desktop decoding and the terminal do not change.
2. The app owns the binding. It binds on the first **View** tap, serializes decode calls, and keeps the binding for a short idle window (prototype recommendation: 30 seconds) so several images do not each pay the cold start. It unbinds after the idle window. There is no `startService` and no automatic service restart: a crashed decoder is restarted only by a later explicit decode attempt.
3. The client has a 20-second timeout for one decoder call. When it expires the client unbinds so the decoder process is killed. Binder death, `DeadObjectException`, `onBindingDied`, a malformed answer, oversized dimensions or a length mismatch all become the same fixed viewer error, “this image cannot be shown”. No decoder exception text or parser detail goes to the UI or logs. The failed image is not retried automatically.
4. The service repeats the input and pixel limits itself. The client does not trust the answer: positive dimensions, at most 2 560 on each side, `width * height * 4 == length`, and the fixed output allocation bound are checked before copying pixels.
5. Input shared memory is mapped read-only in the service. Output is copied once into memory controlled by the app or used once as the bounded source of `copyPixelsFromBuffer`; the app must not keep depending on writable shared memory that the decoder can change. Shared memory is unmapped and closed immediately, and copies that can be wiped are wiped.
6. No new dependency is needed. The production-shaped prototype core is 258 lines of Kotlin/AIDL (`DecoderService`, `DecoderSandbox`, the AIDL interface), plus a thin Rust wrapper and small manifest/process-guard changes. With viewer wiring, lifecycle handling and tests, expect roughly 300–450 lines of production change. The benchmark activity, image generator and measurement scripts are test-only and must not ship.

### API 27 minimum

`SharedMemory` requires API 27. The owner chose to raise `minSdk` from 26 to 27: Android 8.0/API 26 devices stop receiving updates, and no pipe/`ParcelFileDescriptor` fallback is implemented. Android Studio's Play-device distribution metadata from November 2026 reports API 26 at about 0.5% of active devices and API 27+ at 98.6% cumulative.

### App zygote and `prepare_ai`

`android:useAppZygote` (API 29+) can preload code and reduce spawn time and memory sharing for isolated services, but it adds a persistent app-zygote process and makes preloaded state shared with later isolated processes. It does not remove the first cold start: the app zygote itself starts on first use. Since the proposed design keeps a decoder binding warm for a short time instead of spawning many short-lived processes, an app zygote is not recommended for the first implementation. Reconsider it only after a physical-device measurement shows that process startup, not image decoding, dominates.

`prepare_ai` should stay in the main process in the first implementation. It decodes a local image explicitly chosen by the user and then re-encodes it under different limits; it is not the contact-controlled received-document path this amendment addresses. Reusing the sandbox for that decode can be a later separate decision, not a reason to expand this one.

### Decision

Adopt the isolated decoder with warm reuse, not as a spawn-per-image design. The measured warm cost is acceptable compared with the security gain: contact-controlled images no longer decode in the process that holds account state, keys and network access. The price is a slow first open after idle, extra memory for a second process, and the end of updates for Android 8.0/API 26 devices. The decoder binding is kept for a 30-second idle window. There is no app zygote in the first implementation, and `prepare_ai` stays in the main process. The test abort hook and benchmark activity are debug-only and must not ship in the release APK. The release-APK supplement above records the phase-2 cold-start measurement without changing the prototype numbers.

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
