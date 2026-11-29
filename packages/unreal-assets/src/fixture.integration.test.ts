import { mkdtemp, readFile, rm, truncate, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { InMemorySpanExporter, SimpleSpanProcessor } from "@opentelemetry/sdk-trace-base";
import { runtimeObservabilityLayer } from "@ue-shed/observability";
import { ConfigProvider, Effect } from "effect";
import { describe, expect, it } from "vitest";
import {
	AssetReader,
	AssetReaderError,
	assetReaderLayer,
	discoverSavedAssets,
	discoverSavedTables,
	readSavedAsset,
	readSavedTable
} from "./index.js";

const executable = process.env.UE_SHED_UASSET_EXECUTABLE;
const fixtureRoot = fileURLToPath(new URL("../../../fixtures/unreal-project", import.meta.url));
const runReader = <A, E>(effect: Effect.Effect<A, E, AssetReader>) =>
	Effect.runPromise(effect.pipe(Effect.provide(assetReaderLayer({ executable: executable! }))));

describe.skipIf(!executable)("saved authoring fixture", () => {
	it("preserves the native input limit as a non-retry-safe process failure", async () => {
		const directory = await mkdtemp(join(tmpdir(), "ue-shed-uasset-limit-"));
		const assetPath = join(directory, "Oversized.uasset");
		try {
			await writeFile(assetPath, "");
			await truncate(assetPath, 256 * 1024 * 1024 + 1);
			const failures = await runReader(
				Effect.all({
					inspect: readSavedAsset({ assetPath }).pipe(Effect.flip),
					authoring: readSavedTable({ assetPath }).pipe(Effect.flip)
				})
			);
			expect(failures.inspect).toBeInstanceOf(AssetReaderError);
			expect(failures.inspect).toMatchObject({
				kind: "process",
				operation: "inspect",
				path: assetPath,
				exitCode: 7,
				retrySafe: false,
				inspectionError: {
					schema_version: 8,
					status: "error",
					kind: "resource_limit",
					path: assetPath,
					field: null,
					offset: null
				}
			});
			expect(failures.authoring).toBeInstanceOf(AssetReaderError);
			expect(failures.authoring).toMatchObject({
				kind: "process",
				operation: "authoring",
				path: assetPath,
				exitCode: 7,
				retrySafe: false
			});
			expect(JSON.parse(failures.authoring.message)).toMatchObject({
				kind: "resource_limit"
			});
		} finally {
			await rm(directory, { recursive: true, force: true });
		}
	});

	it("discovers DataTables without requiring their paths in advance", async () => {
		const catalog = await runReader(discoverSavedTables({ projectRoot: fixtureRoot }));
		expect(catalog.tables).toHaveLength(12);
		expect(catalog.tables[0]?.objectPath).toBe(
			"/Game/Fixture/Authoring/CDT_Scalars.CDT_Scalars"
		);
		expect(catalog.tables.every((table) => table.authority.kind === "project_files")).toBe(
			true
		);
	});

	it("reads every fixture DataTable through the shared contract", async () => {
		const assets = await runReader(discoverSavedAssets(fixtureRoot));
		const tableAssets = assets.filter((assetPath) => assetPath.includes("Authoring"));
		const snapshots = await Promise.all(
			tableAssets.map((assetPath) => runReader(readSavedTable({ assetPath })))
		);
		expect(snapshots).toHaveLength(12);
		expect(snapshots.map((snapshot) => snapshot.table.kind)).toContain("composite_data_table");
		expect(
			snapshots.some(
				(snapshot) =>
					snapshot.table.objectPath === "/Game/Fixture/Authoring/DT_Opaque.DT_Opaque"
			)
		).toBe(true);

		const byObjectPath = new Map(
			snapshots.map((snapshot) => [snapshot.table.objectPath, snapshot] as const)
		);
		const largeTable = byObjectPath.get(
			"/Game/Fixture/Authoring/DT_LargeScalars.DT_LargeScalars"
		)?.table;
		expect(largeTable?.rows).toHaveLength(10000);
		expect(largeTable?.rows[0]?.name).toBe("Load_00000");
		expect(largeTable?.rows.at(-1)?.name).toBe("Load_09999");
		expect(
			byObjectPath.get("/Game/Fixture/Authoring/DT_Scalars.DT_Scalars")?.table.rows[0]
		).toMatchObject({
			name: "Scalar_Alpha",
			fields: [
				{ name: "Enabled", value: { kind: "bool", value: true } },
				{ name: "Count", value: { kind: "int", value: "7" } },
				{ name: "Ratio", value: { kind: "float", value: 0.25 } },
				{ name: "Key", value: { kind: "name", value: "Alpha" } },
				{
					name: "Notes",
					value: { kind: "string", value: "First deterministic scalar row." }
				}
			]
		});
		expect(
			byObjectPath.get("/Game/Fixture/Authoring/DT_Structs.DT_Structs")?.table.rows[0]
		).toMatchObject({
			name: "Struct_One",
			fields: [
				{
					name: "Nested",
					value: {
						kind: "struct",
						fields: [
							{ name: "Count", value: { kind: "int", value: "3" } },
							{ name: "Label", value: { kind: "string", value: "One" } },
							{
								name: "Offset",
								value: { kind: "vector", x: 10, y: 20, z: 30 }
							}
						]
					}
				},
				{
					name: "Label",
					value: { kind: "string", value: "First nested row" }
				}
			]
		});
		expect(
			byObjectPath.get("/Game/Fixture/Authoring/DT_Containers.DT_Containers")?.table.rows[0]
		).toMatchObject({
			name: "Container_Mixed",
			fields: [
				{
					name: "Sequence",
					value: {
						kind: "array",
						values: [
							{ kind: "int", value: "1" },
							{ kind: "int", value: "2" },
							{ kind: "int", value: "3" }
						]
					}
				},
				{
					name: "Labels",
					value: {
						kind: "set",
						values: [
							{ kind: "name", value: "North" },
							{ kind: "name", value: "South" }
						]
					}
				},
				{
					name: "Weights",
					value: {
						kind: "map",
						entries: [
							{
								key: { kind: "name", value: "Light" },
								value: { kind: "int", value: "1" }
							},
							{
								key: { kind: "name", value: "Heavy" },
								value: { kind: "int", value: "10" }
							}
						]
					}
				}
			]
		});
		expect(
			byObjectPath.get("/Game/Fixture/Authoring/DT_LeftReferences.DT_LeftReferences")?.table
				.rows[0]
		).toMatchObject({
			name: "Left_Alpha",
			fields: [
				{
					name: "Target",
					value: {
						kind: "row_reference",
						rowName: "Right_Alpha",
						tableObjectPath:
							"/Game/Fixture/Authoring/DT_RightReferences.DT_RightReferences"
					}
				}
			]
		});
		expect(
			byObjectPath.get("/Game/Fixture/Authoring/DT_Opaque.DT_Opaque")?.table.rows[0]
		).toMatchObject({
			fields: [
				{
					name: "OpaqueValue",
					value: {
						kind: "struct",
						fields: [
							{ name: "X", value: { kind: "int", value: "17" } },
							{ name: "Y", value: { kind: "int", value: "29" } }
						]
					}
				}
			]
		});
	});

	it("inspects all fixture textures with serialized source dimensions", async () => {
		const assets = (await runReader(discoverSavedAssets(fixtureRoot))).filter(
			(path) => path.includes("Audits\\Textures") || path.includes("Audits/Textures")
		);
		const inspections = await Promise.all(
			assets.map((assetPath) => runReader(readSavedAsset({ assetPath })))
		);
		expect(inspections).toHaveLength(5);
		for (const inspection of inspections) {
			expect(inspection.schema_version).toBe(8);
			const texture = inspection.assets.find(
				(asset) =>
					asset.kind === "UObject" && asset.class_path === "/Script/Engine.Texture2D"
			);
			expect(texture).toBeDefined();
			const source =
				texture?.kind === "UObject"
					? texture.properties.find(
							(property) =>
								property.name === "Source" && property.value_kind === "struct"
						)
					: undefined;
			expect(source?.value_kind).toBe("struct");
			if (source?.value_kind === "struct") {
				expect(
					source.properties.some(
						(property) => property.name === "SizeX" && property.value_kind === "int"
					)
				).toBe(true);
				expect(
					source.properties.some(
						(property) => property.name === "SizeY" && property.value_kind === "int"
					)
				).toBe(true);
			}
		}
	});
});

describe.skipIf(!executable)("saved asset inspection contract", () => {
	const stringTablePath = join(fixtureRoot, "Content", "Fixture", "Text", "ST_Game.uasset");

	it("decodes every committed asset through the v8 inspection boundary", async () => {
		const paths = await runReader(discoverSavedAssets(fixtureRoot));
		const inspections = await Promise.all(
			paths.map((assetPath) => runReader(readSavedAsset({ assetPath })))
		);
		expect(
			new Set(inspections.flatMap(({ assets }) => assets.map(({ kind }) => kind)))
		).toEqual(new Set(["DataTable", "CompositeDataTable", "StringTable", "UObject"]));
		expect(inspections.every(({ schema_version }) => schema_version === 8)).toBe(true);
		const table = inspections
			.flatMap(({ assets }) => assets)
			.find((asset) => asset.object_path === "/Game/Fixture/Authoring/DT_Scalars.DT_Scalars");
		expect(table).toMatchObject({
			kind: "DataTable",
			rows: expect.arrayContaining([
				expect.objectContaining({
					name: "Scalar_Alpha",
					properties: expect.arrayContaining([
						{ name: "Count", type: "IntProperty", value_kind: "int", value: "7" }
					])
				})
			])
		});
	});

	it("decodes exit 6 from stdout and fatal package diagnostics from stderr", async () => {
		const directory = await mkdtemp(join(tmpdir(), "ue-shed-inspection-"));
		try {
			const original = await runReader(readSavedAsset({ assetPath: stringTablePath }));
			const bytes = await readFile(stringTablePath);
			// This single-export fixture starts its class serialization control at the header end.
			bytes[original.package.total_header_size] = 0xff;
			const partialPath = join(directory, "partial.uasset");
			await writeFile(partialPath, bytes);
			const partial = await runReader(readSavedAsset({ assetPath: partialPath }));
			expect(partial).toMatchObject({
				schema_version: 8,
				status: "partial",
				decode_errors: [
					{
						kind: "unsupported_capability",
						object_path: "/Game/Fixture/Text/ST_Game.ST_Game"
					}
				]
			});

			const malformedPath = join(directory, "malformed.uasset");
			await writeFile(malformedPath, bytes.subarray(0, 1));
			const malformed = await runReader(
				Effect.flip(readSavedAsset({ assetPath: malformedPath }))
			);
			expect(malformed).toMatchObject({
				kind: "process",
				exitCode: 2,
				inspectionError: {
					schema_version: 8,
					status: "error",
					kind: "malformed_data",
					path: malformedPath,
					field: "Summary.Tag",
					offset: "0"
				}
			});

			const missingPath = join(directory, "missing.uasset");
			const missing = await runReader(
				Effect.flip(readSavedAsset({ assetPath: missingPath }))
			);
			expect(missing).toMatchObject({
				kind: "process",
				exitCode: 4,
				inspectionError: {
					schema_version: 8,
					status: "error",
					kind: "io",
					path: missingPath,
					field: null,
					offset: null
				}
			});
		} finally {
			await rm(directory, { recursive: true, force: true });
		}
	});

	it("emits structured parsing spans with Rust phase timings for inspect, authoring, and catalog", async () => {
		const exporter = new InMemorySpanExporter();
		const scalarsPath = join(
			fixtureRoot,
			"Content",
			"Fixture",
			"Authoring",
			"DT_Scalars.uasset"
		);
		const spans = await Effect.runPromise(
			Effect.gen(function* () {
				yield* readSavedAsset({ assetPath: scalarsPath });
				yield* readSavedTable({ assetPath: scalarsPath });
				yield* discoverSavedTables({ projectRoot: fixtureRoot });
				yield* Effect.tryPromise(() => exporter.forceFlush());
				return [...exporter.getFinishedSpans()];
			}).pipe(
				Effect.provide(assetReaderLayer({ executable: executable! })),
				Effect.provide(
					runtimeObservabilityLayer({
						serviceName: "ue-shed-uasset-trace-test",
						spanProcessor: new SimpleSpanProcessor(exporter)
					})
				),
				Effect.provide(
					ConfigProvider.layer(
						ConfigProvider.fromUnknown({ UE_SHED_TELEMETRY_MODE: "disabled" })
					)
				)
			)
		);

		const names = new Set(spans.map((span) => span.name));
		expect(names).toContain("unreal_assets.read_asset");
		expect(names).toContain("unreal_assets.read_table");
		expect(names).toContain("unreal_assets.discover_saved_tables");
		expect(names).toContain("unreal_assets.process.exec");
		expect(names).toContain("unreal_assets.json.parse");
		expect(names).toContain("unreal_assets.schema.decode");

		const inspectExec = spans.find(
			(span) =>
				span.name === "unreal_assets.process.exec" &&
				span.attributes["uasset.operation"] === "inspect"
		);
		expect(inspectExec?.attributes["uasset.exit_code"]).toBe(0);
		expect(typeof inspectExec?.attributes["uasset.rust.read_ms"]).toBe("number");
		expect(typeof inspectExec?.attributes["uasset.rust.parse_header_ms"]).toBe("number");
		expect(typeof inspectExec?.attributes["uasset.rust.decode_exports_ms"]).toBe("number");
		expect(typeof inspectExec?.attributes["uasset.rust.serialize_ms"]).toBe("number");

		const authoringExec = spans.find(
			(span) =>
				span.name === "unreal_assets.process.exec" &&
				span.attributes["uasset.operation"] === "authoring"
		);
		expect(typeof authoringExec?.attributes["uasset.rust.decode_exports_ms"]).toBe("number");
		expect(authoringExec?.attributes["uasset.rust.row_count"]).toBeGreaterThan(0);

		const catalogExec = spans.find(
			(span) =>
				span.name === "unreal_assets.process.exec" &&
				span.attributes["uasset.operation"] === "catalog"
		);
		expect(typeof catalogExec?.attributes["uasset.rust.enumerate_ms"]).toBe("number");
		expect(typeof catalogExec?.attributes["uasset.rust.scan_ms"]).toBe("number");
		expect(catalogExec?.attributes["uasset.rust.tables_found"]).toBe(12);
	});
});
