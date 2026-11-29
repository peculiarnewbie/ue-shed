# UAsset parser work catalog

This catalog tracks the next improvements to the read-only classic-package parser and its
TypeScript process boundary. Priorities are ordered by impact divided by implementation effort.

| Priority | Work                                                              | Impact | Effort       | Status   |
| -------- | ----------------------------------------------------------------- | ------ | ------------ | -------- |
| 1        | Preserve UE5 `FVector` double precision                           | High   | Small        | Complete |
| 2        | Preserve structured parser diagnostics in TypeScript              | Medium | Small        | Complete |
| 3        | Add value-level real-fixture conformance tests                    | High   | Medium       | Complete |
| 4        | Define a language-neutral inspection schema                       | High   | Medium       | Complete |
| 5        | Add a minimal batched catalog operation                           | High   | Medium       | Complete |
| 6        | Bound file and stdin input before allocation                      | Medium | Small/medium | Complete |
| 7        | Expand property and native-struct codecs from a capability matrix | High   | Large        | Planned  |
| 8        | Add fuzz targets and a malformed-package regression corpus        | High   | Medium/large | Planned  |
| 9        | Keep capability and compatibility documentation current           | Low    | Small        | Complete |
| 10       | Add bounded header-only package metadata parsing                  | High   | Medium       | Complete |
| 11       | Persist and incrementally invalidate the saved-table catalog      | High   | Medium       | Complete |

## Dependency order

Precision and diagnostic correctness come first. Real-fixture conformance and the shared wire
schema follow because they protect every later codec and compatibility change. Catalog performance
and input bounds can then proceed independently. Broad codec work should be incremental and driven
by checked-in Unreal-generated fixtures. Fuzz failures become ordinary regression tests.

## Current boundary

The supported product boundary is read-only inspection of classic, uncooked, versioned editor
packages. Cooked packages, unversioned properties, IoStore/Zen packages, swapped endianness, UTrace,
and general bulk-data decoding remain out of scope until a product use case changes that decision.

Supporting property tags older than UE5 complete type names is also deferred until UE Shed chooses
an explicit engine compatibility window.

Catalog discovery now reads only the package header needed for names, imports, exports, and resolved
class paths. It does not decode DataTable rows. A versioned cache stores path, size, modified time,
classification, and diagnostics; changed signatures are the only entries reparsed. Full payload
decoding remains the selected-table operation.

Inspection v8 is defined by the [shared JSON Schema](../../packages/protocol/contracts/uasset-inspection/README.md).
Before v8, Rust exposed eight decoded asset families through a flat record and TypeScript accepted
only StringTable, UObject, and the DataTable family. The reader also lost package table metadata,
required a non-null UE3 version and resolved row structure, and surfaced fatal JSON errors as process
text. The shared contract covers the asset variants, package metadata and diagnostics, and preserves
64-bit integers and non-finite floats across the process boundary.

Full-package `inspect` and `authoring` reads default to 256 MiB for both files and stdin. Use
`--max-input-bytes <bytes>` to override that input limit. The parser applies its own allocation
limits during decoding. Input-limit failures report `resource_limit` and exit code 7. Catalog
cache reads have a fixed 256 MiB cap and treat oversized or invalid caches as cache misses.
