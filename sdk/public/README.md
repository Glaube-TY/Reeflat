# Building the author packages

Run `node sdk/public/build.mjs <new-output-directory>` with Node 22.18 or newer.
Run `npm pack --offline --ignore-scripts` in each generated package directory.
Use `cargo build --locked -p reeflat-core --bin verifier` to build the read-only checker.
Set REEFLAT_VERIFIER to the absolute path of that executable.

The build compares symbols.json against the internal barrel. The public groups select the service functions shipped with the record store. The other groups stay private, including native host actions, UI context, file bridges and helpers outside this contract. Classification is an API boundary. It does not grant permissions. The host checks permissions on every call.

The generated ledger.json lives outside both packages. It lists each symbol, its visibility, source group, direct runner methods and public signatures. The error guard and union use the runner's failure codes. The theme package uses the same compiler and icon catalog as the application.

For an offline rehearsal, run `node sdk/public/author-test.mjs <new-directory> <npm-cli.js> <tsc> <verifier>` with the JavaScript entry points of npm and TypeScript. Set REEFLAT_AUTHOR_SAMPLES to the new directory's author subdirectory. Capture the output of `cargo test --offline -p reeflat-core --lib offline_author_samples -- --ignored --nocapture` and pass that log to `node sdk/public/theme-test.mjs <log>`.
