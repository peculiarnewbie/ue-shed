import { readFileSync } from "node:fs";
import { Effect, Schema } from "effect";
import { expect, it } from "vitest";
import { decodeSavedAssetInspection, SavedAssetInspectionResult } from "./uasset-inspection.js";

it("matches the authoritative Draft 2020-12 inspection schema", () => {
	const path = new URL(
		"../contracts/uasset-inspection/v8/inspection.schema.json",
		import.meta.url
	);
	const authoritative: unknown = JSON.parse(readFileSync(path, "utf8"));
	const runtime = Schema.toJsonSchemaDocument(SavedAssetInspectionResult, {
		generateDescriptions: false
	});
	expect({
		$schema: "https://json-schema.org/draft/2020-12/schema",
		$defs: runtime.definitions,
		...runtime.schema
	}).toEqual(authoritative);
});

const fixturePath = new URL(
	"../contracts/uasset-inspection/v8/fixtures/all-assets.json",
	import.meta.url
);
const decode = Schema.decodeUnknownSync(SavedAssetInspectionResult, { onExcessProperty: "error" });

it("accepts every asset and value variant in the shared conformance fixture", () => {
	const fixture: unknown = JSON.parse(readFileSync(fixturePath, "utf8"));
	expect(decode(fixture)).toEqual(fixture);
	expect(Effect.runSync(decodeSavedAssetInspection(fixture))).toEqual(fixture);
});

it("rejects v7, contradictory statuses, unrelated fields and lossy numeric values", () => {
	const decoded = decode(JSON.parse(readFileSync(fixturePath, "utf8")));
	if (decoded.status !== "ok") throw new Error("Expected the complete inspection fixture");
	const withProperty = (value: object) => ({
		...decoded,
		assets: [
			{
				kind: "UObject",
				object_path: "/Game/Example.Object",
				class_path: "/Script/CoreUObject.Object",
				tail_bytes: 0,
				properties: [{ name: "Value", type: "Property", ...value }]
			}
		]
	});

	for (const invalid of [
		{ ...decoded, schema_version: 7 },
		{ ...decoded, status: "partial" },
		{
			...decoded,
			decode_errors: [{ object_path: "Object", kind: "malformed_data", message: "test" }]
		},
		{ ...decoded, extra: true },
		{ ...decoded, package: { ...decoded.package, extra: 1 } },
		{ ...decoded, assets: [{ kind: "StringTable", object_path: "Object", rows: [] }] },
		withProperty({ value_kind: "int", value: 9_007_199_254_740_992 }),
		withProperty({ value_kind: "int", value: "-0" }),
		withProperty({ value_kind: "uint", value: "-1" }),
		withProperty({ value_kind: "double", value: null }),
		withProperty({ value_kind: "float", value: Infinity }),
		withProperty({ value_kind: "bool", value: true, size: 0 }),
		withProperty({ value_kind: "text", history: "base", value: "Label", namespace: "UI" }),
		withProperty({ value_kind: "int_point", x: 2_147_483_648, y: 0 }),
		withProperty({ value_kind: "raw", reason: "test", size: -1 })
	]) {
		expect(() => decode(invalid)).toThrow();
		expect(() => Effect.runSync(decodeSavedAssetInspection(invalid))).toThrow();
	}
});
