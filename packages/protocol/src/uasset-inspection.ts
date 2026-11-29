import { Effect, Schema, Tuple } from "effect";

export const UASSET_INSPECTION_VERSION = 8;

const SafeCount = Schema.Int.check(
	Schema.isBetween({ minimum: 0, maximum: Number.MAX_SAFE_INTEGER })
).annotate({ identifier: "SafeCount" });
const Uint32 = Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 4_294_967_295 })).annotate({
	identifier: "Uint32"
});
const Int32 = Schema.Int.check(
	Schema.isBetween({ minimum: -2_147_483_648, maximum: 2_147_483_647 })
).annotate({ identifier: "Int32" });
const SignedDecimal = Schema.String.check(Schema.isPattern(/^(?:0|-?[1-9][0-9]{0,18})$/)).annotate({
	identifier: "SignedDecimal"
});
const UnsignedDecimal = Schema.String.check(Schema.isPattern(/^(?:0|[1-9][0-9]{0,19})$/)).annotate({
	identifier: "UnsignedDecimal"
});
const InspectionFloat = Schema.Union([
	Schema.Finite.check(
		Schema.isBetween({ minimum: -Number.MAX_VALUE, maximum: Number.MAX_VALUE })
	),
	Schema.Literals(["nan", "infinity", "-infinity"])
]).annotate({ identifier: "InspectionFloat" });

const stringKinds = ["name", "enum", "string", "guid", "soft_object_path"] as const;

const scalarValues = [
	Schema.Struct({ value_kind: Schema.Literal("bool"), value: Schema.Boolean }),
	Schema.Struct({ value_kind: Schema.Literal("int"), value: SignedDecimal }),
	Schema.Struct({ value_kind: Schema.Literal("uint"), value: UnsignedDecimal }),
	Schema.Struct({ value_kind: Schema.Literals(["float", "double"]), value: InspectionFloat }),
	Schema.Struct({ value_kind: Schema.Literals(stringKinds), value: Schema.String }),
	Schema.Struct({
		value_kind: Schema.Literal("text"),
		value: Schema.String,
		history: Schema.Literal("none")
	}),
	Schema.Struct({
		value_kind: Schema.Literal("text"),
		value: Schema.String,
		history: Schema.Literal("base"),
		namespace: Schema.String,
		key: Schema.String
	}),
	Schema.Struct({
		value_kind: Schema.Literal("object_ref"),
		value: Schema.NullOr(Schema.String)
	}),
	Schema.Struct({
		row_name: Schema.String,
		table_object_path: Schema.NullOr(Schema.String),
		value_kind: Schema.Literal("data_table_row_handle")
	}),
	Schema.Struct({
		value_kind: Schema.Literal("vector"),
		x: InspectionFloat,
		y: InspectionFloat,
		z: InspectionFloat
	}),
	Schema.Struct({
		value_kind: Schema.Literal("int_point"),
		x: Int32,
		y: Int32
	})
] as const;

const RawValue = Schema.Struct({
	value_kind: Schema.Literal("raw"),
	reason: Schema.String,
	size: SafeCount
});

// Recursive codec annotations describe the back edges. The union defines their runtime shape.
export type SavedPropertyValue =
	| (typeof scalarValues)[number]["Type"]
	| typeof RawValue.Type
	| { readonly value_kind: "array" | "set"; readonly values: readonly SavedPropertyValue[] }
	| {
			readonly value_kind: "map";
			readonly entries: readonly {
				readonly key: SavedPropertyValue;
				readonly value: SavedPropertyValue;
			}[];
	  }
	| { readonly value_kind: "struct"; readonly properties: readonly SavedProperty[] };

export type SavedProperty = SavedPropertyValue & {
	readonly name: string;
	readonly type: string;
};

export const SavedPropertyValue: Schema.Codec<SavedPropertyValue> = Schema.suspend(
	() => SavedPropertyValueUnion
).annotate({ identifier: "SavedPropertyValue" });

export const SavedProperty: Schema.Codec<SavedProperty> = Schema.suspend(() =>
	SavedPropertyValueUnion.mapMembers(
		Tuple.map(Schema.fieldsAssign({ name: Schema.String, type: Schema.String }))
	)
).annotate({ identifier: "SavedProperty" });

const SavedPropertyValues = Schema.Array(SavedPropertyValue).annotate({
	identifier: "SavedPropertyValues"
});

const SavedPropertyValueUnion = Schema.Union([
	...scalarValues,
	Schema.Struct({
		value_kind: Schema.Literals(["array", "set"]),
		values: SavedPropertyValues
	}),
	Schema.Struct({
		value_kind: Schema.Literal("map"),
		entries: Schema.Array(Schema.Struct({ key: SavedPropertyValue, value: SavedPropertyValue }))
	}),
	Schema.Struct({
		value_kind: Schema.Literal("struct"),
		properties: Schema.Array(SavedProperty)
	}),
	RawValue
]);

const decodeErrorKinds = [
	"malformed_data",
	"resource_limit",
	"unsupported_format",
	"unsupported_version",
	"unsupported_capability"
] as const;
const objectPath = { object_path: Schema.String };
const classedAsset = { ...objectPath, class_path: Schema.String };
const properties = Schema.Array(SavedProperty);
const objectProperties = {
	...classedAsset,
	object_guid: Schema.optionalKey(Schema.String),
	properties
};

export const SavedAssetDecodeError = Schema.Struct({
	...objectPath,
	class_path: Schema.optionalKey(Schema.String),
	kind: Schema.Literals(decodeErrorKinds),
	message: Schema.String
}).annotate({ identifier: "SavedAssetDecodeError" });
export type SavedAssetDecodeError = typeof SavedAssetDecodeError.Type;

const InspectedAsset = Schema.Union([
	Schema.Struct({
		kind: Schema.Literals(["DataTable", "CompositeDataTable"]),
		...objectPath,
		row_struct: Schema.optionalKey(Schema.String),
		parent_tables: Schema.Array(Schema.String),
		row_count: SafeCount,
		rows: Schema.Array(Schema.Struct({ name: Schema.String, properties }))
	}),
	Schema.Struct({
		kind: Schema.Literal("CurveTable"),
		...classedAsset,
		properties,
		row_count: SafeCount,
		curve_rows: Schema.Array(
			Schema.Struct({
				name: Schema.String,
				keys: Schema.Array(Schema.Struct({ time: InspectionFloat, value: InspectionFloat }))
			})
		)
	}),
	Schema.Struct({
		kind: Schema.Literal("StringTable"),
		...classedAsset,
		string_table_namespace: Schema.String,
		string_table_entries: Schema.Array(
			Schema.Struct({ key: Schema.String, source: Schema.String })
		)
	}),
	Schema.Struct({
		kind: Schema.Literals(["DataAsset", "PrimaryDataAsset"]),
		...objectProperties
	}),
	Schema.Struct({ kind: Schema.Literal("UObject"), ...objectProperties, tail_bytes: SafeCount }),
	Schema.Struct({
		kind: Schema.Literal("Skeleton"),
		...objectProperties,
		bones: Schema.Array(Schema.Struct({ name: Schema.String, parent_index: Int32 }))
	}),
	Schema.Struct({
		kind: Schema.Literal("Enum"),
		...classedAsset,
		enum_cpp_form: Schema.Literals(["Regular", "Namespaced", "EnumClass"]),
		enum_entries: Schema.Array(
			Schema.Struct({
				name: Schema.String,
				value: SignedDecimal,
				display_name: Schema.optionalKey(Schema.String)
			})
		)
	}),
	Schema.Struct({
		kind: Schema.Literal("Struct"),
		...classedAsset,
		struct_flags: Uint32,
		struct_fields: Schema.Array(
			Schema.Struct({
				name: Schema.String,
				type: Schema.String,
				referenced_path: Schema.optionalKey(Schema.String),
				display_name: Schema.optionalKey(Schema.String)
			})
		),
		properties
	})
]).annotate({ identifier: "InspectedAsset" });

const PackageTable = Schema.Struct({ count: Uint32, offset: SafeCount }).annotate({
	identifier: "PackageTable"
});
const InspectionPackage = Schema.Struct({
	name: Schema.String,
	version: Schema.Struct({
		legacy_file: Int32,
		legacy_ue3: Schema.NullOr(Int32),
		ue4: Int32,
		ue5: Int32,
		licensee: Int32
	}),
	package_flags: Uint32,
	summary_size: SafeCount,
	total_header_size: Uint32,
	names: PackageTable,
	soft_object_paths: Schema.optionalKey(
		Schema.Struct({ ...PackageTable.fields, parsed_count: SafeCount })
	),
	imports: PackageTable,
	exports: PackageTable
}).annotate({ identifier: "InspectionPackage" });

const envelope = { schema_version: Schema.Literal(UASSET_INSPECTION_VERSION), path: Schema.String };
const inspection = {
	...envelope,
	package: InspectionPackage,
	assets: Schema.Array(InspectedAsset)
};
const InspectionOk = Schema.Struct({
	...inspection,
	status: Schema.Literal("ok"),
	decode_errors: Schema.Array(SavedAssetDecodeError).check(Schema.isMaxLength(0))
});
const InspectionPartial = Schema.Struct({
	...inspection,
	status: Schema.Literal("partial"),
	decode_errors: Schema.Array(SavedAssetDecodeError).check(Schema.isMinLength(1))
});

export const SavedAssetInspection = Schema.Union([InspectionOk, InspectionPartial]);
export type SavedAssetInspection = typeof SavedAssetInspection.Type;

export const SavedAssetInspectionError = Schema.Struct({
	...envelope,
	status: Schema.Literal("error"),
	kind: Schema.Literals(["io", ...decodeErrorKinds]),
	message: Schema.String,
	field: Schema.NullOr(Schema.String),
	offset: Schema.NullOr(UnsignedDecimal)
});
export type SavedAssetInspectionError = typeof SavedAssetInspectionError.Type;

export const SavedAssetInspectionResult = Schema.Union([
	InspectionOk,
	InspectionPartial,
	SavedAssetInspectionError
]);

const MAX_FAST_DECODE_DEPTH = 128;
const SIGNED_DECIMAL_RE = /^(?:0|-?[1-9][0-9]{0,18})$/;
const UNSIGNED_DECIMAL_RE = /^(?:0|[1-9][0-9]{0,19})$/;
const DECODE_ERROR_KIND_SET = new Set<string>(decodeErrorKinds);

function isPlainObject(value: unknown): value is Record<string, unknown> {
	if (typeof value !== "object" || value === null) return false;
	const proto = Object.getPrototypeOf(value) as unknown;
	return proto === Object.prototype || proto === null;
}

function keyCount(value: Record<string, unknown>): number {
	let count = 0;
	for (const _ in value) count++;
	return count;
}

function isSafeCount(value: unknown): value is number {
	return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isUint32(value: unknown): value is number {
	return (
		typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= 4_294_967_295
	);
}

function isInt32(value: unknown): value is number {
	return (
		typeof value === "number" &&
		Number.isInteger(value) &&
		value >= -2_147_483_648 &&
		value <= 2_147_483_647
	);
}

function isSignedDecimal(value: unknown): value is string {
	return typeof value === "string" && SIGNED_DECIMAL_RE.test(value);
}

function isUnsignedDecimal(value: unknown): value is string {
	return typeof value === "string" && UNSIGNED_DECIMAL_RE.test(value);
}

function isInspectionFloat(value: unknown): boolean {
	return (
		(typeof value === "number" && Number.isFinite(value)) ||
		value === "nan" ||
		value === "infinity" ||
		value === "-infinity"
	);
}

function isStringArray(value: unknown): value is readonly string[] {
	if (!Array.isArray(value)) return false;
	for (let i = 0; i < value.length; i++) {
		if (typeof value[i] !== "string") return false;
	}
	return true;
}

function isStrictSavedPropertyValue(value: unknown, extraKeys: number, depth: number): boolean {
	if (depth > MAX_FAST_DECODE_DEPTH || !isPlainObject(value)) return false;
	switch (value.value_kind) {
		case "bool":
			return typeof value.value === "boolean" && keyCount(value) === 2 + extraKeys;
		case "int":
			return isSignedDecimal(value.value) && keyCount(value) === 2 + extraKeys;
		case "uint":
			return isUnsignedDecimal(value.value) && keyCount(value) === 2 + extraKeys;
		case "float":
		case "double":
			return isInspectionFloat(value.value) && keyCount(value) === 2 + extraKeys;
		case "name":
		case "enum":
		case "string":
		case "guid":
		case "soft_object_path":
			return typeof value.value === "string" && keyCount(value) === 2 + extraKeys;
		case "text":
			if (typeof value.value !== "string") return false;
			if (value.history === "none") return keyCount(value) === 3 + extraKeys;
			if (value.history === "base") {
				return (
					typeof value.namespace === "string" &&
					typeof value.key === "string" &&
					keyCount(value) === 5 + extraKeys
				);
			}
			return false;
		case "object_ref":
			return (
				(value.value === null || typeof value.value === "string") &&
				keyCount(value) === 2 + extraKeys
			);
		case "data_table_row_handle":
			return (
				typeof value.row_name === "string" &&
				(value.table_object_path === null || typeof value.table_object_path === "string") &&
				keyCount(value) === 3 + extraKeys
			);
		case "vector":
			return (
				isInspectionFloat(value.x) &&
				isInspectionFloat(value.y) &&
				isInspectionFloat(value.z) &&
				keyCount(value) === 4 + extraKeys
			);
		case "int_point":
			return isInt32(value.x) && isInt32(value.y) && keyCount(value) === 3 + extraKeys;
		case "array":
		case "set": {
			if (!Array.isArray(value.values) || keyCount(value) !== 2 + extraKeys) return false;
			for (let i = 0; i < value.values.length; i++) {
				if (!isStrictSavedPropertyValue(value.values[i], 0, depth + 1)) return false;
			}
			return true;
		}
		case "map": {
			if (!Array.isArray(value.entries) || keyCount(value) !== 2 + extraKeys) return false;
			for (let i = 0; i < value.entries.length; i++) {
				const entry = value.entries[i];
				if (
					!isPlainObject(entry) ||
					keyCount(entry) !== 2 ||
					!isStrictSavedPropertyValue(entry.key, 0, depth + 1) ||
					!isStrictSavedPropertyValue(entry.value, 0, depth + 1)
				) {
					return false;
				}
			}
			return true;
		}
		case "struct": {
			if (!Array.isArray(value.properties) || keyCount(value) !== 2 + extraKeys) return false;
			return isStrictSavedProperties(value.properties, depth + 1);
		}
		case "raw":
			return (
				typeof value.reason === "string" &&
				isSafeCount(value.size) &&
				keyCount(value) === 3 + extraKeys
			);
		default:
			return false;
	}
}

function isStrictSavedProperty(value: unknown, depth: number): boolean {
	return (
		isPlainObject(value) &&
		typeof value.name === "string" &&
		typeof value.type === "string" &&
		isStrictSavedPropertyValue(value, 2, depth)
	);
}

function isStrictSavedProperties(value: unknown, depth: number): boolean {
	if (!Array.isArray(value)) return false;
	for (let i = 0; i < value.length; i++) {
		if (!isStrictSavedProperty(value[i], depth)) return false;
	}
	return true;
}

function isStrictObjectProperties(
	asset: Record<string, unknown>,
	extraRequiredKeys: number
): boolean {
	if (
		typeof asset.object_path !== "string" ||
		typeof asset.class_path !== "string" ||
		!isStrictSavedProperties(asset.properties, 0)
	) {
		return false;
	}
	let expected = 4 + extraRequiredKeys;
	if ("object_guid" in asset) {
		if (typeof asset.object_guid !== "string") return false;
		expected++;
	}
	return keyCount(asset) === expected;
}

function isStrictInspectedAsset(value: unknown): boolean {
	if (!isPlainObject(value) || typeof value.object_path !== "string") return false;
	switch (value.kind) {
		case "DataTable":
		case "CompositeDataTable": {
			if (
				!isStringArray(value.parent_tables) ||
				!isSafeCount(value.row_count) ||
				!Array.isArray(value.rows)
			) {
				return false;
			}
			let expected = 5;
			if ("row_struct" in value) {
				if (typeof value.row_struct !== "string") return false;
				expected = 6;
			}
			if (keyCount(value) !== expected) return false;
			for (let i = 0; i < value.rows.length; i++) {
				const row = value.rows[i];
				if (
					!isPlainObject(row) ||
					typeof row.name !== "string" ||
					keyCount(row) !== 2 ||
					!isStrictSavedProperties(row.properties, 0)
				) {
					return false;
				}
			}
			return true;
		}
		case "CurveTable": {
			if (
				typeof value.class_path !== "string" ||
				!isSafeCount(value.row_count) ||
				!Array.isArray(value.curve_rows) ||
				keyCount(value) !== 6 ||
				!isStrictSavedProperties(value.properties, 0)
			) {
				return false;
			}
			for (let i = 0; i < value.curve_rows.length; i++) {
				const row = value.curve_rows[i];
				if (
					!isPlainObject(row) ||
					typeof row.name !== "string" ||
					!Array.isArray(row.keys) ||
					keyCount(row) !== 2
				) {
					return false;
				}
				for (let j = 0; j < row.keys.length; j++) {
					const key = row.keys[j];
					if (
						!isPlainObject(key) ||
						!isInspectionFloat(key.time) ||
						!isInspectionFloat(key.value) ||
						keyCount(key) !== 2
					) {
						return false;
					}
				}
			}
			return true;
		}
		case "StringTable": {
			if (
				typeof value.class_path !== "string" ||
				typeof value.string_table_namespace !== "string" ||
				!Array.isArray(value.string_table_entries) ||
				keyCount(value) !== 5
			) {
				return false;
			}
			for (let i = 0; i < value.string_table_entries.length; i++) {
				const entry = value.string_table_entries[i];
				if (
					!isPlainObject(entry) ||
					typeof entry.key !== "string" ||
					typeof entry.source !== "string" ||
					keyCount(entry) !== 2
				) {
					return false;
				}
			}
			return true;
		}
		case "DataAsset":
		case "PrimaryDataAsset":
			return isStrictObjectProperties(value, 0);
		case "UObject":
			return isSafeCount(value.tail_bytes) && isStrictObjectProperties(value, 1);
		case "Skeleton": {
			if (!Array.isArray(value.bones) || !isStrictObjectProperties(value, 1)) return false;
			for (let i = 0; i < value.bones.length; i++) {
				const bone = value.bones[i];
				if (
					!isPlainObject(bone) ||
					typeof bone.name !== "string" ||
					!isInt32(bone.parent_index) ||
					keyCount(bone) !== 2
				) {
					return false;
				}
			}
			return true;
		}
		case "Enum": {
			if (
				typeof value.class_path !== "string" ||
				(value.enum_cpp_form !== "Regular" &&
					value.enum_cpp_form !== "Namespaced" &&
					value.enum_cpp_form !== "EnumClass") ||
				!Array.isArray(value.enum_entries) ||
				keyCount(value) !== 5
			) {
				return false;
			}
			for (let i = 0; i < value.enum_entries.length; i++) {
				const entry = value.enum_entries[i];
				if (
					!isPlainObject(entry) ||
					typeof entry.name !== "string" ||
					!isSignedDecimal(entry.value)
				) {
					return false;
				}
				let expected = 2;
				if ("display_name" in entry) {
					if (typeof entry.display_name !== "string") return false;
					expected = 3;
				}
				if (keyCount(entry) !== expected) return false;
			}
			return true;
		}
		case "Struct": {
			if (
				typeof value.class_path !== "string" ||
				!isUint32(value.struct_flags) ||
				!Array.isArray(value.struct_fields) ||
				keyCount(value) !== 6 ||
				!isStrictSavedProperties(value.properties, 0)
			) {
				return false;
			}
			for (let i = 0; i < value.struct_fields.length; i++) {
				const field = value.struct_fields[i];
				if (
					!isPlainObject(field) ||
					typeof field.name !== "string" ||
					typeof field.type !== "string"
				) {
					return false;
				}
				let expected = 2;
				if ("referenced_path" in field) {
					if (typeof field.referenced_path !== "string") return false;
					expected++;
				}
				if ("display_name" in field) {
					if (typeof field.display_name !== "string") return false;
					expected++;
				}
				if (keyCount(field) !== expected) return false;
			}
			return true;
		}
		default:
			return false;
	}
}

function isStrictPackageTable(value: unknown): boolean {
	return (
		isPlainObject(value) &&
		isUint32(value.count) &&
		isSafeCount(value.offset) &&
		keyCount(value) === 2
	);
}

function isStrictInspectionPackage(value: unknown): boolean {
	if (
		!isPlainObject(value) ||
		typeof value.name !== "string" ||
		!isPlainObject(value.version) ||
		!isUint32(value.package_flags) ||
		!isSafeCount(value.summary_size) ||
		!isUint32(value.total_header_size) ||
		!isStrictPackageTable(value.names) ||
		!isStrictPackageTable(value.imports) ||
		!isStrictPackageTable(value.exports)
	) {
		return false;
	}
	const version = value.version;
	if (
		!isInt32(version.legacy_file) ||
		(version.legacy_ue3 !== null && !isInt32(version.legacy_ue3)) ||
		!isInt32(version.ue4) ||
		!isInt32(version.ue5) ||
		!isInt32(version.licensee) ||
		keyCount(version) !== 5
	) {
		return false;
	}
	let expected = 8;
	if ("soft_object_paths" in value) {
		const paths = value.soft_object_paths;
		if (
			!isPlainObject(paths) ||
			!isUint32(paths.count) ||
			!isSafeCount(paths.offset) ||
			!isSafeCount(paths.parsed_count) ||
			keyCount(paths) !== 3
		) {
			return false;
		}
		expected = 9;
	}
	return keyCount(value) === expected;
}

function isStrictDecodeError(value: unknown): boolean {
	if (
		!isPlainObject(value) ||
		typeof value.object_path !== "string" ||
		typeof value.kind !== "string" ||
		!DECODE_ERROR_KIND_SET.has(value.kind) ||
		typeof value.message !== "string"
	) {
		return false;
	}
	let expected = 3;
	if ("class_path" in value) {
		if (typeof value.class_path !== "string") return false;
		expected = 4;
	}
	return keyCount(value) === expected;
}

function isStrictSavedAssetInspection(value: unknown): value is SavedAssetInspection {
	if (
		!isPlainObject(value) ||
		value.schema_version !== UASSET_INSPECTION_VERSION ||
		typeof value.path !== "string" ||
		!Array.isArray(value.assets) ||
		!Array.isArray(value.decode_errors) ||
		keyCount(value) !== 6
	) {
		return false;
	}
	if (value.status === "ok") {
		if (value.decode_errors.length !== 0) return false;
	} else if (value.status === "partial") {
		if (value.decode_errors.length === 0) return false;
	} else {
		return false;
	}
	if (!isStrictInspectionPackage(value.package)) return false;
	for (let i = 0; i < value.decode_errors.length; i++) {
		if (!isStrictDecodeError(value.decode_errors[i])) return false;
	}
	for (let i = 0; i < value.assets.length; i++) {
		if (!isStrictInspectedAsset(value.assets[i])) return false;
	}
	return true;
}

const strict = { onExcessProperty: "error" } as const;
const decodeSavedAssetInspectionSchema = Schema.decodeUnknownEffect(SavedAssetInspection, strict);
export const decodeSavedAssetInspection: typeof decodeSavedAssetInspectionSchema = (
	input,
	overrideOptions
) => {
	if (overrideOptions === undefined && isStrictSavedAssetInspection(input)) {
		return Effect.succeed(input);
	}
	return decodeSavedAssetInspectionSchema(input, overrideOptions);
};
export const decodeSavedAssetInspectionError = Schema.decodeUnknownEffect(
	SavedAssetInspectionError,
	strict
);
