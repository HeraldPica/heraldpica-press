# HeraldPica Press

Typeset vertical text using configurable page geometry, columns and annotations. The Rust workspace separates the document model, layout engine and command line interface.

The example project can be typeset without a font. Rendering requires a locally available font. The public templates use generated decoration and paper samples.

See [Command output](docs/en/cli.md).

## Local checks

Use a Rust toolchain with edition 2024 support.

```sh
cargo test --workspace --locked
```

These checks exercise software behavior. They do not establish production performance.

## License

[Apache License 2.0](LICENSE) applies to the code. External resources are subject to their own terms.

[Explore HeraldPica](https://github.com/HeraldPica/heraldpica)
