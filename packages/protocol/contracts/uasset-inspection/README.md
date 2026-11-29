# UAsset inspection wire contract

The [Draft 2020-12 JSON Schema](v8/inspection.schema.json) is the language-neutral authority for
`uasset inspect <path|-> --format json`. The Rust producer and the Effect schemas in
`@ue-shed/protocol` implement this contract. The schema describes one JSON document per result.
A path of `-` identifies stdin.

| Exit code  | Stream | Status    | Meaning                                                                                                          |
| ---------- | ------ | --------- | ---------------------------------------------------------------------------------------------------------------- |
| 0          | stdout | `ok`      | Package parsed and no export reported a decode error.                                                            |
| 6          | stdout | `partial` | Package parsed and at least one export reported a decode error. Successfully decoded exports remain in `assets`. |
| 2, 3, 4, 7 | stderr | `error`   | Fatal malformed data, unsupported package, input I/O failure, or resource limit, respectively.                   |

Usage and output failures use exits 64 and 5 with process diagnostics. A fatal package error
includes its parser `kind`, message, and nullable field and byte offset. An I/O error has no field
or offset. Each export decode error carries an object path, optional class path, kind, and message.

## Inspection evidence

- The envelope includes package versions, flags, header sizes, and name, import, export, and
  optional soft-object-path table locations. `legacy_ue3` is nullable.
- Each asset has its own `kind` and fields. Lists applicable to the kind are present even when
  empty. A DataTable may lack a resolved `row_struct`. Object GUIDs and display names are optional.
- Property records carry `name`, Unreal `type`, and the fields for their `value_kind`. Container
  members carry values without record names or types. Maps preserve their decoded key/value pairs.
- Property `int` and enum ordinals encode signed 64-bit values as canonical decimal strings. Property
  `uint` and fatal error offsets encode unsigned 64-bit values the same way. The schema checks
  decimal spelling and digit count. The producer's integer types constrain its values to the signed
  or unsigned 64-bit range. Convert to a big-integer type when exact arithmetic is needed.
- Floats, doubles, vector components, and curve key coordinates are JSON numbers for finite values.
  The tokens `"nan"`, `"infinity"`, and `"-infinity"` preserve the corresponding non-finite values.
- Counts and bounded header offsets are non-negative JSON integers within the interoperable
  safe-integer range. Flags and signed 32-bit fields have narrower bounds.
- `raw` describes an undecoded property payload. It carries a reason and the known byte count
  (zero for nested values without a separately tracked span). `tail_bytes` counts opaque bytes
  following a generic object's decoded properties. These are inspection evidence and may appear
  with `status: "ok"`.

## Versioning and conformance

Version 8 succeeds the previously unshared version 7 inspection format. It adds an explicit
asset union, preserves package metadata through the TypeScript boundary, requires empty lists and
zero tail counts where applicable, and removes unrelated fields from asset variants. It also
changes integer and non-finite float encodings and versions fatal errors alongside successful
results. Readers require the declared schema version. The catalog and authoring commands use their
own wire formats.

Changes to a version's accepted shapes, discriminants, or value encodings require a new version
directory and a coordinated producer and consumer update. Update the JSON Schema and conformance
fixtures first. Then update the Effect schemas and Rust producer. `pnpm check` compares the Effect
projection to the authoritative schema, checks runtime decoding, and exercises the CLI against
committed Unreal packages. The [shared conformance fixture](v8/fixtures/all-assets.json) covers
variants and numeric edge cases that the committed packages do not exercise.
