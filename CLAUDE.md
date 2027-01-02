## StreamSalvage

Desktop MP4 crash-recovery app. Tauri 2 (Rust backend) + React + TypeScript + Tailwind. Bundles FFmpeg as a sidecar binary at `binaries/ffmpeg`.

### Project structure

```
src/                      React frontend
  App.tsx                 Root component — step-based renderer
  hooks/useRepair.ts      All repair state via useReducer (the god hook)
  lib/tauriCommands.ts    Typed IPC wrappers (invoke + dialog plugin)
  types/index.ts          AppStep, RepairState, TauriRepairResult
  components/
    DropZone.tsx           File drop/click target (broken or reference variant)
    StepTabs.tsx           Progress indicator
    ReferenceExplainer.tsx Explains what a reference file is
    NoReferenceWarning.tsx Skip-reference toggle
    RepairProgress.tsx     Live progress bar + log
    VideoPreview.tsx       Preview repaired output
    ExportPanel.tsx        Save + license validation UI

src-tauri/src/main.rs     Rust backend — all 9 Tauri commands
src-tauri/src/program.rs  `hidden()`: starts FFmpeg and other programs without a console window; use it for every new launch
src-tauri/src/rebuild/    Index rebuilder: mod (scan + write), mp4 (boxes), video (common to the formats), gopro (the labels in front of every frame), h264, hevc, av1, aac (exact frame lengths), aac_tables
src-tauri/tauri.conf.json App config (780×620 fixed window, ffmpeg sidecar)
```

### Repair flow

`broken` → `reference` → `repairing` → `preview` → `export`

- **No reference**: FFmpeg stream copy (`-c copy -avoid_negative_ts make_zero`). Only works when the file still has its index (`moov`); a crashed standard MP4 has none, and the app then asks for a reference.
- **With reference**: stream copy if the index survived, otherwise `rebuild::rebuild_index` walks the `mdat`, recognises each video frame (H.264, HEVC, AV1) and sound frame (AAC-LC, or PCM in packets of one size), and writes a new index using the reference's track descriptions. It first rehearses on the reference itself and refuses if the result differs from the reference's own index, so an unsupported recorder is an error, not noise. `rebuild::check_decodes` then decodes the start of the result (and, if that has errors, samples from all of it), so a mismatched reference is an error, not a broken file.
- **GoPro** (since 1.0.4): every item in the `mdat` but the first has a 16-byte label in front (`GP`, type, flag, size, duration, display offset), so `Scan::run_labelled` follows those instead of guessing. The first picture's label is all zeros. A GoPro reference at another frame rate is refused by comparing picture and sound length; other recorders are not checked, because phones vary their rate.
- **Mostly empty files** (since 1.0.4): when at least half of the file is space that was never written, `RepairResult.notice` says so and the preview screen shows it before the Buy button.
- **Not supported**: Opus and ALAC sound, AAC above 48 kHz, PCM together with AV1 or with a data track, and cameras other than GoPro that write telemetry between every frame (an occasional data track is stepped over). Real camera files tested: a crashed DJI drone file (H.264, no sound) and a crashed Xiaomi 14 file (4K H.264 + AAC) came back whole; GoPro's own 8 samples (Hero 5 to 8, Karma, Fusion, Max, all H.264) come back packet for packet with the index removed, but no really crashed GoPro file and no HEVC GoPro file was found to test. OBS 33.1 was: killed mid-recording (with `obs-ffmpeg-mux`, as in a power cut) in H.264, HEVC and AV1 on an AMD card and x264, with up to three AAC or two PCM tracks, its standard MP4/MOV files all came back whole. Its hybrid and fragmented MP4s keep an index as they go, so they need only the stream copy, without the last second or two.
- **Released**: 1.0.3 added HEVC, AV1, PCM, data tracks, uneven frame rates, better handling of damage and no console window during repairs; 1.0.4 added GoPro and the mostly-empty notice. The site promises only what the published version does, so change its formats and its download link together, when a release is out. Every guide with a download button says which formats work (`landing/test/guides.test.mjs` checks this). `landing/public/llms.txt` repeats the version, price, formats and test results for AI assistants, so change it with the home page. Say on the site only what was tested, and keep the untrunc guide fair: that tool is free, maintained and has a Windows version with a window. Do not quote success percentages; none were ever measured.

### Tauri commands (Rust → frontend)

| Command | Purpose |
|---|---|
| `repair_no_reference` | FFmpeg stream copy, single attempt |
| `repair_with_reference` | Stream copy, else index rebuild from the reference |
| `validate_license` | POST `{ licenseKey }` to `https://streamsalvage.com/api/validate-license`. Errors when the server fails or is unreachable; only a clear `valid: false` returns false, because startup deletes the stored key on false |
| `get_stored_license` / `save_stored_license` / `clear_stored_license` | Read / write / delete `%APPDATA%\StreamSalvage\license.json` |
| `open_file_in_player` | `cmd /c start` on Windows (the UI only ever passes the 30 s preview clip) |
| `save_repaired_file` | `std::fs::copy` from the work folder to the user's destination; refuses without a stored license |
| `cleanup_work_files` | Empties the private work folder (called on reset and at app start) |

### Key notes

- Payments: Stripe Checkout from the landing site (`landing/pages/api/create-checkout.js`). The Stripe webhook (`api/webhook.js`) generates a `SS-XXXXXXXX-XXXXXXXX-XXXXXXXX-XXXXXXXX` key, stores it in Upstash Redis and emails it via Brevo. The app validates keys against `api/validate-license.js`. No payment secrets are compiled into the app; `STREAMSALVAGE_LICENSE_API_URL` (build time) can override the endpoint. Debug builds without it accept any `TEST-` key.
- The Stripe account is shared with other products, and the webhook is sent every `checkout.session.completed` on it. It only issues a key when `session.metadata.product === 'StreamSalvage'` (set in `create-checkout.js`) — do not remove that check. If the Brevo email fails the webhook returns 500 so Stripe retries, and the retry re-sends the same key (`session:{id}` → key, `emailed:{id}` marks it sent). The success page also shows the key via `api/session-license.js`. Landing tests: `npm test` in `landing/`.
- Upstash archives a free database after about two weeks without use, which breaks license validation (it did from June to December 2026). `api/health.js` runs daily by Vercel cron, writes one key to keep the database active, and emails support if that fails. Do not remove the cron.
- Site analytics are first-party and deliberately minimal, because they share the Redis quota with license validation: `public/t.js` (injected into the static pages by `pages/[[...path]].js`; `public/index.html` and `public/guides/index.html` carry the tag inline because Vercel serves those two statically) reports only a visit, a download click and a Buy click to `api/track.js`, which bumps daily counters (`stats:YYYY-MM-DD`, see `lib/stats.js`) — 4 Redis commands per visit, 2 per click, capped at 500 events a day per server instance. `checkout_created` and `purchase` are counted server-side. No cookies or visitor ids. Report: `npm run stats` in `landing/`. Do not add per-page-view events.
- Visitors who are not on Windows (phones, Macs) see an "email me the download link" form in the home page hero (`public/index.html`; every guide's download button points at `/#download`). `api/email-link.js` sends one Brevo email with `https://www.streamsalvage.com/?utm_source=email-link#download` and counts `email_link`. It is not a mailing list: the address is never stored, only a one-day SHA-256 key (`emaillink:{hash}`) that stops repeat sends. Because anyone can type any address, it has a honeypot field, a same-site check and a cap of 30 sends a day per server instance (`lib/rateLimit.js`) — keep those. 2 Redis commands per send.
- Demo video (youtu.be/TUb5yrPieyA, filmed with 1.0.4) on the home page and the OBS guide: a plain link with our own picture (`obs-crash-demo.jpg`) that `public/demo-video.js` swaps for the YouTube player on click, so nothing loads from YouTube before that. Keep it that way (`landing/test/demo-video.test.mjs` checks it). A new video also means a new `VideoObject` on both pages and a new link in `llms.txt`.
- Guides were cut from 27 to 16 on 2 January 2027, because thin pages about the same problem were not indexed. Add a section to an existing guide before adding a new one. A merged or renamed guide goes in `landing/lib/retiredGuides.js`, which `next.config.js` turns into permanent redirects; never drop entries. Every guide needs a 30 to 70 word answer under the title, the author and date, and steps or a table (`landing/test/guides.test.mjs` checks these, and that `sitemap.xml` has the same date). Screenshots in `public/guides/img` are from our own 1.0.4 test, so retake them when the app's screens change.
- Repairs are written to the private work folder (`app_local_data_dir()/work/{stem}_recovered.mp4`), never next to the broken file. On success FFmpeg also cuts `{stem}_recovered_preview.mp4` (`-t 30 -c copy`); that clip is the free preview. The full file only reaches the user via `save_repaired_file` after license validation. This is the paywall — do not reintroduce writing next to the input.
- Progress bar during repair is simulated (90% over 3 s); jumps to 100% on success.

## graphify

This project has a knowledge graph at graphify-out/ with god nodes, community structure, and cross-file relationships.

Rules:
- For codebase questions, first run `graphify query "<question>"` when graphify-out/graph.json exists. Use `graphify path "<A>" "<B>"` for relationships and `graphify explain "<concept>"` for focused concepts. These return a scoped subgraph, usually much smaller than GRAPH_REPORT.md or raw grep output.
- If graphify-out/wiki/index.md exists, use it for broad navigation instead of raw source browsing.
- Read graphify-out/GRAPH_REPORT.md only for broad architecture review or when query/path/explain do not surface enough context.
- After modifying code, run `graphify update .` to keep the graph current (AST-only, no API cost).
