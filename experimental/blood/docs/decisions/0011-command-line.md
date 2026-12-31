# 0011. The command line with Blood's `cli`, made to print the reference's words

State: accepted. One question is open for the project owner (the last section).

## Problem

The command line is part of the product: options, bounds, defaults, the help page, the text
of every usage error, and the exit statuses. Scripts and habits depend on all of it. The
reference gets it from clap, whose wording is distinctive.

## Relevant Rust implementation

`src/options.rs`: a struct with `#[derive(Parser)]`; value parsers with ranges; a help
footer; `--mount-port` declared as requiring `--export`. clap produces the help page and
errors such as:

```
error: invalid value '0' for '--interval <MS>': must be a whole number of milliseconds from 1 to 1000

For more information, try '--help'.
```

## Blood-native alternatives

1. Parse `std.os.args()` by hand and write every text ourselves. Full control, and a second
   implementation of what a library does.
2. The standard `cli` library: `@derive(cli.Command)` on a struct, own value types through
   `cli.Value`, and library-made help and errors.

## Selected approach

Alternative 2, with the smallest adjustments that make the output the reference's:

- A private struct `Arguments` derives the parser; attributes give each option its value
  name, default and help sentence, in the reference's words.
- Each bounded number is a small type with `impl cli.Value` (`Interval`, `Timeout`, `Count`,
  `Port`, `MountPort`) whose error detail is the reference's sentence.
- The help footer, the version line, the usage line and the wrapping are set on the library's
  description of the command at run time (`cli.with_after_help`, `cli.with_version`,
  `cli.with_usage_lines`, `cli.with_wrap(spec, 0)`).
- Two things the derive cannot express are checked after parsing: at least one target, and
  no flag given twice (`--json` and `--reserved-port` are declared as counters so that a
  repetition can be seen and refused).
- One function, `as_the_reference_says`, edits the library's usage text where clap's differs:
  how the targets are written in the usage line, and no usage paragraph after an invalid
  value.
- The public result is a plain struct, `Options`, with no trace of the library.

## Reasoning

The library does the parsing, which is the part with the edge cases (`--opt=value`, options
after targets, `--`). What remains is a few dozen lines of adjustment, and the tests hold
the result byte for byte, so a library change cannot alter the product's text unnoticed.

## Tradeoffs

The adjustments work on the text the library produces. That is fragile across library
versions (risk R11). It is the price of byte-identical output; the alternative was to accept
visibly different help and errors.

## Evidence

`scripts/compare-cli.py`: of 36 command lines, 33 give the same standard output, standard
error and exit status as the reference, the whole help page among them.
`options_tests.blood` holds the help page and the error texts as fixtures.

## Known limitations

Three command lines get different words with the same exit status 2:

| Command line | Why it differs |
| --- | --- |
| `--port -1 x` | clap takes `-1` for an unknown option; `cli` takes it for the value of `--port` and refuses it as out of range |
| `--mount-port 5 y` | clap reports `--export` as a missing required argument; `cli` reports that `--mount-port` requires `--export` |
| `--count 3` (no target) | clap's usage line repeats the options that were typed; ours shows only the missing target |

The list of compared command lines is a sample. Others may differ; each one found is to be
added to the script.

## Conditions to revisit

**Open question for the project owner:** are these three to be made identical? Each can be,
with more text editing of the kind described above (and for the first, a check before
parsing). The implementer's recommendation is to leave them: the exit status is the same,
the messages are correct and arguably clearer, and each fix adds fragile code. If scripts
are known to match on these texts, that changes the answer.

Also revisit when the toolchain is upgraded, since the library's wording may change.
