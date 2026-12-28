# Contributing to REFINErs

REFINErs is community-based and started from a new seed. There are many ways to help, and
none of them require writing Rust. This guide follows the structure of the OpenRefine
project's contributing guide, adapted to this project's toolchain and workflow; it is not
affiliated with that project.

This file is the standard for everyone who contributes, human or agent.

## Provide peer user support

Answer questions, reproduce bug reports, and turn vague reports into a minimal case with
the input data, the expression or import options used, and what was expected. A precise
reproduction is often worth more than a fix.

## Review contributions

Review is the project's main quality gate. Useful review comments point at a specific
file and line, state the behaviour that is wrong rather than the style that is disliked,
and say what evidence would settle the question. Automated review is welcome on these
terms too.

## Contribute documentation

Documentation describes the current state of the project. Do not add changelogs, decision
logs, dated revision notes or retrospectives; state what is true now.

The README is a short hub: what the project is, how to run it, and links out. Detail
belongs in `docs/`. The feature matrix in [docs/parity.md](docs/parity.md) must stay
factual: every capability row names the function, type or module that implements it, and
anything not implemented stays marked as not started.

## Contribute benchmarking data

Independent measurements are valuable, especially comparisons against OpenRefine. The
tooling lives in `scripts/` and `crates/bench/`; see [scripts/README.md](scripts/README.md).
Report the environment with any number: hardware, toolchain, JDK if OpenRefine was
involved, dataset size, and the number of repetitions. A timing without its environment
and its variance is not a result.

## Contribute code

### Setting up

```
git clone https://github.com/mgbilby/REFINErs.git
# or over SSH:
# git clone git@github.com:mgbilby/REFINErs.git
cd REFINErs
cargo build
cargo test
```

Rust is the only toolchain. The project does not use Node.js, Python, npm, Maven or any JVM
build tooling; using a JVM only to run OpenRefine for comparison is fine.

### Conventions

* Prefer a maintained crate over hand-written code. A hand-rolled implementation is
  acceptable only when nothing suitable exists, and the reason must be documented.
* Target-agnostic logic belongs in `refiners-core` first; browser surface follows in
  `refiners-app` and `refiners-web`.
* Untrusted input boundaries (importers, expression evaluation, template rendering,
  persistence loading) need resource budgets and tests that exercise them.
* Match the surrounding style, naming and error handling. No commentary comments; explain
  intent in documentation where it belongs.

### Tests

Every behavioural change needs a test. Run the narrowest useful target first, then the
workspace:

```
cargo test -p refiners-core
cargo test --workspace
```

If you touch the browser crates, check them for the wasm target as well:

```
cargo check --target wasm32-unknown-unknown -p refiners-app -p refiners-web
```

### Submitting a change

Open a pull request targeting `main` on https://github.com/mgbilby/REFINErs, or send a
patch scoped to one concern. Say what was verified and how.

Commit message conventions:

* Commit messages are plain, descriptive and present-tense. No co-author trailers, no
  "generated with" lines, and no agent, tool or product branding.

For a pull request, patch, or review request, include:

* the smallest input that shows the behaviour;
* the command or expression used;
* the observed and expected result;
* the tests you ran and their output.

### Licensing of contributions

Contributions are accepted under the project's BSD 3-Clause licence ([LICENSE.md](LICENSE.md));
by submitting a change you agree it may be distributed under those terms. If your change
includes code or data derived from another project, say so in the change and add its
attribution to [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

### New functionality

Large features should start as a description of the observable behaviour being targeted,
including which OpenRefine behaviour it mirrors, before any code. The project tracks
OpenRefine's behaviour deliberately but is not bound by its architecture: it is acceptable,
and sometimes necessary, to reach the same observable result by a different design. Record
such deviations in [docs/parity.md](docs/parity.md).

## Contribute as an AI agent

Automated and agentic contributions are welcome on the same terms as human ones:

* Read this guide before the first change.
* Keep changes scoped; do not reformat or refactor unrelated code.
* Do not add dependencies without documenting why a maintained crate is insufficient.
* Never claim verification you did not perform. If a check could not run, say so and say
  why.
* Report the environment with any measurement, and state what remains unmeasured.
* Prefer precise references (`path:line`) over prose summaries in reviews.
