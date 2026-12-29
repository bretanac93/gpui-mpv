# Contributing

`cargo test` runs the tests that need nothing installed. The full suite needs
libmpv, and ffmpeg to make its test videos:

```sh
scripts/make-test-media.sh 40 tests
cargo test -- --include-ignored
```

The tests use a stand-in for the video surface, so also look at the picture. The
player example has a seek bar, track selection and, on `i`, statistics:

```sh
cargo run --release --example player -- film.mkv
```

Please don't put private URLs or tokens in issues, logs or commits. By
contributing you agree to license your work under Apache-2.0.
