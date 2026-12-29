# Contributing

Install the [build requirements](README.md#requirements), then run `cargo test`
for the tests that do not require libmpv. The full suite requires libmpv and
FFmpeg:

```sh
scripts/make-test-media.sh 40 tests
cargo test -- --include-ignored
```

To verify video rendering and playback controls, run the player example. Press
`i` to display playback statistics:

```sh
cargo run --release --example player -- film.mkv
```

On Linux and macOS, the stress example reports frame presentation statistics
during window resizing and fullscreen transitions:

```sh
cargo run --release --example stress -- film.mkv
```

Remove private URLs and tokens from issues, logs and commits. By contributing
you agree to license your work under Apache-2.0.
