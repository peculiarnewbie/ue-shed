import { Effect, Schema } from "effect";

export const AUTHORING_SNAPSHOT_CONTRACT_VERSION = { major: 2, minor: 1 } as const;
export const AUTHORING_MUTATION_CONTRACT_VERSION = { major: 1, minor: 1 } as const;
export const AUTHORING_TABLE_LIST_CONTRACT_VERSION = { major: 1, minor: 0 } as const;

const NonNegativeInt = Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)).annotate({
	identifier: "NonNegativeInt"
});
const FloatValue = Schema.Union([Schema.Finite, Schema.Literals(["nan", "infinity", "-infinity"])]);

export type AuthoringValue =
	| { readonly kind: "bool"; readonly value: boolean }
	| { readonly kind: "int"; readonly value: string }
	| { readonly kind: "uint"; readonly value: string }
	| { readonly kind: "float"; readonly value: number | "nan" | "infinity" | "-infinity" }
	| { readonly kind: "double"; readonly value: number | "nan" | "infinity" | "-infinity" }
	| {
			readonly kind: "name" | "enum" | "string" | "text" | "guid" | "soft_object_path";
			readonly value: string;
	  }
	| { readonly kind: "object_ref"; readonly value: string | null }
	| {
			readonly kind: "row_reference";
			readonly tableObjectPath: string | null;
			readonly rowName: string;
	  }
	| { readonly kind: "vector"; readonly x: number; readonly y: number; readonly z: number }
	| { readonly kind: "array" | "set"; readonly values: readonly AuthoringValue[] }
	| {
			readonly kind: "map";
			readonly entries: readonly {
				readonly key: AuthoringValue;
				readonly value: AuthoringValue;
			}[];
	  }
	| { readonly kind: "struct"; readonly fields: readonly AuthoringFieldValue[] }
	| { readonly kind: "unsupported"; readonly reason: string; readonly byteSize: number };

export interface AuthoringFieldValue {
	readonly name: string;
	readonly typeName: string;
	readonly value: AuthoringValue;
}

export const AuthoringValue: Schema.Codec<AuthoringValue> = Schema.suspend(
	() => AuthoringValueUnion
).annotate({ identifier: "AuthoringValue" });

export const AuthoringFieldValue: Schema.Codec<AuthoringFieldValue> = Schema.Struct({
	name: Schema.String,
	typeName: Schema.String,
	value: AuthoringValue
}).annotate({ identifier: "AuthoringFieldValue" });

const textValueSchemas = [
	Schema.Struct({ kind: Schema.Literal("name"), value: Schema.String }),
	Schema.Struct({ kind: Schema.Literal("enum"), value: Schema.String }),
	Schema.Struct({ kind: Schema.Literal("string"), value: Schema.String }),
	Schema.Struct({ kind: Schema.Literal("text"), value: Schema.String }),
	Schema.Struct({ kind: Schema.Literal("guid"), value: Schema.String }),
	Schema.Struct({ kind: Schema.Literal("soft_object_path"), value: Schema.String })
] as const;
const AuthoringValueUnion: Schema.Codec<AuthoringValue> = Schema.Union([
	Schema.Struct({ kind: Schema.Literal("bool"), value: Schema.Boolean }),
	Schema.Struct({ kind: Schema.Literal("int"), value: Schema.String }),
	Schema.Struct({ kind: Schema.Literal("uint"), value: Schema.String }),
	Schema.Struct({ kind: Schema.Literal("float"), value: FloatValue }),
	Schema.Struct({ kind: Schema.Literal("double"), value: FloatValue }),
	...textValueSchemas,
	Schema.Struct({ kind: Schema.Literal("object_ref"), value: Schema.NullOr(Schema.String) }),
	Schema.Struct({
		kind: Schema.Literal("row_reference"),
		rowName: Schema.String,
		tableObjectPath: Schema.NullOr(Schema.String)
	}),
	Schema.Struct({
		kind: Schema.Literal("vector"),
		x: Schema.Finite,
		y: Schema.Finite,
		z: Schema.Finite
	}),
	Schema.Struct({ kind: Schema.Literal("array"), values: Schema.Array(AuthoringValue) }),
	Schema.Struct({ kind: Schema.Literal("set"), values: Schema.Array(AuthoringValue) }),
	Schema.Struct({
		kind: Schema.Literal("map"),
		entries: Schema.Array(Schema.Struct({ key: AuthoringValue, value: AuthoringValue }))
	}),
	Schema.Struct({ kind: Schema.Literal("struct"), fields: Schema.Array(AuthoringFieldValue) }),
	Schema.Struct({
		byteSize: NonNegativeInt,
		kind: Schema.Literal("unsupported"),
		reason: Schema.String
	})
]);

export const AuthoringRow = Schema.Struct({
	id: Schema.String,
	name: Schema.String,
	fields: Schema.Array(AuthoringFieldValue)
});
export type AuthoringRow = Schema.Schema.Type<typeof AuthoringRow>;

export const AuthoringTableList = Schema.Struct({
	contract: Schema.Struct({
		name: Schema.Literal("unreal-authoring-table-list"),
		version: Schema.Struct({
			major: Schema.Literal(1),
			minor: NonNegativeInt
		})
	}),
	objectPaths: Schema.Array(Schema.String)
}).annotate({ identifier: "AuthoringTableList" });
export type AuthoringTableList = Schema.Schema.Type<typeof AuthoringTableList>;

const AuthoringAuthority = Schema.Union([
	Schema.Struct({ kind: Schema.Literal("project_files"), packageName: Schema.String }),
	Schema.Struct({
		kind: Schema.Literal("live_editor"),
		producerId: Schema.String,
		sessionId: Schema.String
	})
]);

const AuthoringDiagnostic = Schema.Struct({
	code: Schema.String,
	message: Schema.String,
	path: Schema.optionalKey(Schema.String)
});

const AuthoringTable = Schema.Struct({
	kind: Schema.Literals(["data_table", "composite_data_table"]),
	objectPath: Schema.String,
	rowStruct: Schema.String,
	parentTables: Schema.Array(Schema.String),
	rows: Schema.Array(AuthoringRow)
});

export const AuthoringTableSnapshotV1 = Schema.Struct({
	contract: Schema.Struct({
		name: Schema.Literal("unreal-authoring"),
		version: Schema.Struct({
			major: Schema.Literal(1),
			minor: NonNegativeInt
		})
	}),
	authority: AuthoringAuthority,
	completeness: Schema.Literals(["complete", "partial"]),
	table: AuthoringTable,
	diagnostics: Schema.Array(AuthoringDiagnostic)
}).annotate({ identifier: "AuthoringTableSnapshotV1" });
export type AuthoringTableSnapshotV1 = Schema.Schema.Type<typeof AuthoringTableSnapshotV1>;

export interface AuthoringEnumOption {
	readonly name: string;
	readonly displayName?: string | undefined;
}

export type AuthoringTypeDescriptor =
	| {
			readonly kind: "scalar";
			readonly valueKind:
				| "bool"
				| "int"
				| "uint"
				| "float"
				| "double"
				| "name"
				| "string"
				| "text"
				| "guid";
	  }
	| {
			readonly kind: "enum";
			readonly enumPath?: string | undefined;
			readonly options: readonly AuthoringEnumOption[];
	  }
	| {
			readonly kind: "reference";
			readonly valueKind: "object_ref" | "soft_object_path";
			readonly target:
				| { readonly status: "known"; readonly classPath: string }
				| { readonly status: "unknown" };
	  }
	| { readonly kind: "row_reference" }
	| { readonly kind: "vector" }
	| { readonly kind: "array" | "set"; readonly element: AuthoringTypeDescriptor }
	| {
			readonly kind: "map";
			readonly key: AuthoringTypeDescriptor;
			readonly value: AuthoringTypeDescriptor;
	  }
	| {
			readonly kind: "struct";
			readonly structPath?: string | undefined;
			readonly fields: readonly AuthoringFieldDescriptor[];
	  }
	| { readonly kind: "unsupported"; readonly reason: string; readonly typeName: string };

export interface AuthoringFieldDescriptor {
	readonly id: string;
	readonly name: string;
	readonly typeName: string;
	readonly type: AuthoringTypeDescriptor;
	readonly editability:
		| { readonly kind: "editable" }
		| { readonly kind: "read_only"; readonly reason: string };
	readonly presence: "required" | "optional" | "unknown";
	readonly annotations: {
		readonly displayName?: string | undefined;
		readonly description?: string | undefined;
		readonly deprecated: boolean;
		readonly readOnly: boolean;
		readonly clampMin?: string | undefined;
		readonly clampMax?: string | undefined;
		readonly step?: string | undefined;
		readonly unit?: string | undefined;
		readonly rowReference?:
			| { readonly status: "known"; readonly tableObjectPath: string }
			| { readonly status: "unknown" }
			| undefined;
	};
	readonly defaultValue:
		| { readonly status: "known"; readonly value: AuthoringValue }
		| { readonly status: "unknown" };
}

export const AuthoringTypeDescriptor: Schema.Codec<AuthoringTypeDescriptor> = Schema.suspend(
	() => AuthoringTypeDescriptorUnion
).annotate({ identifier: "AuthoringTypeDescriptor" });

export const AuthoringFieldDescriptor: Schema.Codec<AuthoringFieldDescriptor> = Schema.Struct({
	annotations: Schema.Struct({
		clampMax: Schema.optionalKey(Schema.String),
		clampMin: Schema.optionalKey(Schema.String),
		deprecated: Schema.Boolean,
		description: Schema.optionalKey(Schema.String),
		displayName: Schema.optionalKey(Schema.String),
		readOnly: Schema.Boolean,
		rowReference: Schema.optionalKey(
			Schema.Union([
				Schema.Struct({ status: Schema.Literal("known"), tableObjectPath: Schema.String }),
				Schema.Struct({ status: Schema.Literal("unknown") })
			])
		),
		step: Schema.optionalKey(Schema.String),
		unit: Schema.optionalKey(Schema.String)
	}),
	defaultValue: Schema.Union([
		Schema.Struct({ status: Schema.Literal("known"), value: AuthoringValue }),
		Schema.Struct({ status: Schema.Literal("unknown") })
	]),
	editability: Schema.Union([
		Schema.Struct({ kind: Schema.Literal("editable") }),
		Schema.Struct({ kind: Schema.Literal("read_only"), reason: Schema.String })
	]),
	id: Schema.String,
	name: Schema.String,
	presence: Schema.Literals(["required", "optional", "unknown"]),
	type: AuthoringTypeDescriptor,
	typeName: Schema.String
}).annotate({ identifier: "AuthoringFieldDescriptor" });

const AuthoringTypeDescriptorUnion: Schema.Codec<AuthoringTypeDescriptor> = Schema.Union([
	Schema.Struct({
		kind: Schema.Literal("scalar"),
		valueKind: Schema.Literals([
			"bool",
			"int",
			"uint",
			"float",
			"double",
			"name",
			"string",
			"text",
			"guid"
		])
	}),
	Schema.Struct({
		enumPath: Schema.optionalKey(Schema.String),
		kind: Schema.Literal("enum"),
		options: Schema.Array(
			Schema.Struct({ displayName: Schema.optionalKey(Schema.String), name: Schema.String })
		)
	}),
	Schema.Struct({
		kind: Schema.Literal("reference"),
		target: Schema.Union([
			Schema.Struct({ classPath: Schema.String, status: Schema.Literal("known") }),
			Schema.Struct({ status: Schema.Literal("unknown") })
		]),
		valueKind: Schema.Literals(["object_ref", "soft_object_path"])
	}),
	Schema.Struct({ kind: Schema.Literal("row_reference") }),
	Schema.Struct({ kind: Schema.Literal("vector") }),
	Schema.Struct({
		element: AuthoringTypeDescriptor,
		kind: Schema.Literals(["array", "set"])
	}),
	Schema.Struct({
		key: AuthoringTypeDescriptor,
		kind: Schema.Literal("map"),
		value: AuthoringTypeDescriptor
	}),
	Schema.Struct({
		fields: Schema.Array(AuthoringFieldDescriptor),
		kind: Schema.Literal("struct"),
		structPath: Schema.optionalKey(Schema.String)
	}),
	Schema.Struct({
		kind: Schema.Literal("unsupported"),
		reason: Schema.String,
		typeName: Schema.String
	})
]);

export const AuthoringTableSnapshotV2 = Schema.Struct({
	contract: Schema.Struct({
		name: Schema.Literal("unreal-authoring"),
		version: Schema.Struct({
			major: Schema.Literal(2),
			minor: NonNegativeInt
		})
	}),
	authority: AuthoringAuthority,
	completeness: Schema.Literals(["complete", "partial"]),
	diagnostics: Schema.Array(AuthoringDiagnostic),
	fingerprint: Schema.Union([
		Schema.Struct({
			algorithm: Schema.Literal("sha256"),
			status: Schema.Literal("available"),
			value: Schema.String,
			version: NonNegativeInt
		}),
		Schema.Struct({ reason: Schema.String, status: Schema.Literal("unavailable") })
	]),
	producer: Schema.Struct({ name: Schema.String, version: Schema.String }),
	table: Schema.Struct({
		...AuthoringTable.fields,
		packageName: Schema.String,
		schema: Schema.Union([
			Schema.Struct({
				fields: Schema.Array(AuthoringFieldDescriptor),
				source: Schema.Literals(["saved_package", "live_reflection"]),
				status: Schema.Literal("available")
			}),
			Schema.Struct({ reason: Schema.String, status: Schema.Literal("unavailable") })
		])
	})
}).annotate({ identifier: "AuthoringTableSnapshotV2" });
export type AuthoringTableSnapshotV2 = Schema.Schema.Type<typeof AuthoringTableSnapshotV2>;

export const AuthoringTableSnapshot = Schema.Union([
	AuthoringTableSnapshotV1,
	AuthoringTableSnapshotV2
]).annotate({ identifier: "AuthoringTableSnapshot" });
export type AuthoringTableSnapshot = Schema.Schema.Type<typeof AuthoringTableSnapshot>;

export type AuthoringSnapshotCompatibility =
	| { readonly status: "current"; readonly snapshot: AuthoringTableSnapshotV2 }
	| {
			readonly status: "legacy_read_only";
			readonly snapshot: AuthoringTableSnapshotV1;
			readonly recovery: string;
	  };

export function classifyAuthoringSnapshot(
	snapshot: AuthoringTableSnapshot
): AuthoringSnapshotCompatibility {
	if ("producer" in snapshot) return { snapshot, status: "current" };
	return {
		recovery: "Refresh this table from a producer that supports authoring snapshot v2.",
		snapshot,
		status: "legacy_read_only"
	};
}

const MAX_FAST_DECODE_DEPTH = 128;

const scalarValueKinds = new Set([
	"bool",
	"int",
	"uint",
	"float",
	"double",
	"name",
	"string",
	"text",
	"guid"
]);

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

function isNonNegativeInt(value: unknown): value is number {
	return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isFiniteNumber(value: unknown): value is number {
	return typeof value === "number" && Number.isFinite(value);
}

function isFloatValue(value: unknown): boolean {
	return (
		isFiniteNumber(value) || value === "nan" || value === "infinity" || value === "-infinity"
	);
}

function isStringArray(value: unknown): value is readonly string[] {
	if (!Array.isArray(value)) return false;
	for (let i = 0; i < value.length; i++) {
		if (typeof value[i] !== "string") return false;
	}
	return true;
}

function isStrictAuthoringValue(value: unknown, depth = 0): value is AuthoringValue {
	if (depth > MAX_FAST_DECODE_DEPTH || !isPlainObject(value)) return false;
	switch (value.kind) {
		case "bool":
			return typeof value.value === "boolean" && keyCount(value) === 2;
		case "int":
		case "uint":
		case "name":
		case "enum":
		case "string":
		case "text":
		case "guid":
		case "soft_object_path":
			return typeof value.value === "string" && keyCount(value) === 2;
		case "float":
		case "double":
			return isFloatValue(value.value) && keyCount(value) === 2;
		case "object_ref":
			return (
				(value.value === null || typeof value.value === "string") && keyCount(value) === 2
			);
		case "row_reference":
			return (
				typeof value.rowName === "string" &&
				(value.tableObjectPath === null || typeof value.tableObjectPath === "string") &&
				keyCount(value) === 3
			);
		case "vector":
			return (
				isFiniteNumber(value.x) &&
				isFiniteNumber(value.y) &&
				isFiniteNumber(value.z) &&
				keyCount(value) === 4
			);
		case "array":
		case "set": {
			if (!Array.isArray(value.values) || keyCount(value) !== 2) return false;
			for (let i = 0; i < value.values.length; i++) {
				if (!isStrictAuthoringValue(value.values[i], depth + 1)) return false;
			}
			return true;
		}
		case "map": {
			if (!Array.isArray(value.entries) || keyCount(value) !== 2) return false;
			for (let i = 0; i < value.entries.length; i++) {
				const entry = value.entries[i];
				if (
					!isPlainObject(entry) ||
					keyCount(entry) !== 2 ||
					!isStrictAuthoringValue(entry.key, depth + 1) ||
					!isStrictAuthoringValue(entry.value, depth + 1)
				) {
					return false;
				}
			}
			return true;
		}
		case "struct": {
			if (!Array.isArray(value.fields) || keyCount(value) !== 2) return false;
			for (let i = 0; i < value.fields.length; i++) {
				if (!isStrictAuthoringFieldValue(value.fields[i], depth + 1)) return false;
			}
			return true;
		}
		case "unsupported":
			return (
				typeof value.reason === "string" &&
				isNonNegativeInt(value.byteSize) &&
				keyCount(value) === 3
			);
		default:
			return false;
	}
}

function isStrictAuthoringFieldValue(value: unknown, depth: number): boolean {
	return (
		isPlainObject(value) &&
		typeof value.name === "string" &&
		typeof value.typeName === "string" &&
		keyCount(value) === 3 &&
		isStrictAuthoringValue(value.value, depth)
	);
}

function isStrictAuthoringRow(value: unknown): boolean {
	if (
		!isPlainObject(value) ||
		typeof value.id !== "string" ||
		typeof value.name !== "string" ||
		!Array.isArray(value.fields) ||
		keyCount(value) !== 3
	) {
		return false;
	}
	for (let i = 0; i < value.fields.length; i++) {
		if (!isStrictAuthoringFieldValue(value.fields[i], 0)) return false;
	}
	return true;
}

function isStrictAuthoringAuthority(value: unknown): boolean {
	if (!isPlainObject(value)) return false;
	if (value.kind === "project_files") {
		return typeof value.packageName === "string" && keyCount(value) === 2;
	}
	if (value.kind === "live_editor") {
		return (
			typeof value.producerId === "string" &&
			typeof value.sessionId === "string" &&
			keyCount(value) === 3
		);
	}
	return false;
}

function isStrictAuthoringDiagnostic(value: unknown): boolean {
	if (
		!isPlainObject(value) ||
		typeof value.code !== "string" ||
		typeof value.message !== "string"
	) {
		return false;
	}
	let expected = 2;
	if ("path" in value) {
		if (typeof value.path !== "string") return false;
		expected = 3;
	}
	return keyCount(value) === expected;
}

function isStrictAuthoringTypeDescriptor(value: unknown, depth: number): boolean {
	if (depth > MAX_FAST_DECODE_DEPTH || !isPlainObject(value)) return false;
	switch (value.kind) {
		case "scalar":
			return (
				typeof value.valueKind === "string" &&
				scalarValueKinds.has(value.valueKind) &&
				keyCount(value) === 2
			);
		case "enum": {
			if (!Array.isArray(value.options)) return false;
			let expected = 2;
			if ("enumPath" in value) {
				if (typeof value.enumPath !== "string") return false;
				expected = 3;
			}
			if (keyCount(value) !== expected) return false;
			for (let i = 0; i < value.options.length; i++) {
				const option = value.options[i];
				if (!isPlainObject(option) || typeof option.name !== "string") return false;
				let optionExpected = 1;
				if ("displayName" in option) {
					if (typeof option.displayName !== "string") return false;
					optionExpected = 2;
				}
				if (keyCount(option) !== optionExpected) return false;
			}
			return true;
		}
		case "reference": {
			if (
				(value.valueKind !== "object_ref" && value.valueKind !== "soft_object_path") ||
				!isPlainObject(value.target) ||
				keyCount(value) !== 3
			) {
				return false;
			}
			const target = value.target;
			if (target.status === "unknown") return keyCount(target) === 1;
			if (target.status === "known") {
				return typeof target.classPath === "string" && keyCount(target) === 2;
			}
			return false;
		}
		case "row_reference":
		case "vector":
			return keyCount(value) === 1;
		case "array":
		case "set":
			return (
				keyCount(value) === 2 && isStrictAuthoringTypeDescriptor(value.element, depth + 1)
			);
		case "map":
			return (
				keyCount(value) === 3 &&
				isStrictAuthoringTypeDescriptor(value.key, depth + 1) &&
				isStrictAuthoringTypeDescriptor(value.value, depth + 1)
			);
		case "struct": {
			if (!Array.isArray(value.fields)) return false;
			let expected = 2;
			if ("structPath" in value) {
				if (typeof value.structPath !== "string") return false;
				expected = 3;
			}
			if (keyCount(value) !== expected) return false;
			for (let i = 0; i < value.fields.length; i++) {
				if (!isStrictAuthoringFieldDescriptor(value.fields[i], depth + 1)) return false;
			}
			return true;
		}
		case "unsupported":
			return (
				typeof value.reason === "string" &&
				typeof value.typeName === "string" &&
				keyCount(value) === 3
			);
		default:
			return false;
	}
}

function isStrictAuthoringFieldDescriptor(value: unknown, depth: number): boolean {
	if (
		depth > MAX_FAST_DECODE_DEPTH ||
		!isPlainObject(value) ||
		typeof value.id !== "string" ||
		typeof value.name !== "string" ||
		typeof value.typeName !== "string" ||
		(value.presence !== "required" &&
			value.presence !== "optional" &&
			value.presence !== "unknown") ||
		keyCount(value) !== 8
	) {
		return false;
	}
	const editability = value.editability;
	if (!isPlainObject(editability)) return false;
	if (editability.kind === "editable") {
		if (keyCount(editability) !== 1) return false;
	} else if (editability.kind === "read_only") {
		if (typeof editability.reason !== "string" || keyCount(editability) !== 2) return false;
	} else {
		return false;
	}
	const defaultValue = value.defaultValue;
	if (!isPlainObject(defaultValue)) return false;
	if (defaultValue.status === "unknown") {
		if (keyCount(defaultValue) !== 1) return false;
	} else if (defaultValue.status === "known") {
		if (
			keyCount(defaultValue) !== 2 ||
			!isStrictAuthoringValue(defaultValue.value, depth + 1)
		) {
			return false;
		}
	} else {
		return false;
	}
	const annotations = value.annotations;
	if (
		!isPlainObject(annotations) ||
		typeof annotations.deprecated !== "boolean" ||
		typeof annotations.readOnly !== "boolean"
	) {
		return false;
	}
	let annotationKeys = 2;
	for (const optionalKey of [
		"clampMax",
		"clampMin",
		"description",
		"displayName",
		"step",
		"unit"
	] as const) {
		if (optionalKey in annotations) {
			if (typeof annotations[optionalKey] !== "string") return false;
			annotationKeys++;
		}
	}
	if ("rowReference" in annotations) {
		const rowRef = annotations.rowReference;
		if (!isPlainObject(rowRef)) return false;
		if (rowRef.status === "unknown") {
			if (keyCount(rowRef) !== 1) return false;
		} else if (rowRef.status === "known") {
			if (typeof rowRef.tableObjectPath !== "string" || keyCount(rowRef) !== 2) return false;
		} else {
			return false;
		}
		annotationKeys++;
	}
	if (keyCount(annotations) !== annotationKeys) return false;
	return isStrictAuthoringTypeDescriptor(value.type, depth + 1);
}

function isStrictAuthoringTableBase(table: Record<string, unknown>): boolean {
	if (
		(table.kind !== "data_table" && table.kind !== "composite_data_table") ||
		typeof table.objectPath !== "string" ||
		typeof table.rowStruct !== "string" ||
		!isStringArray(table.parentTables) ||
		!Array.isArray(table.rows)
	) {
		return false;
	}
	for (let i = 0; i < table.rows.length; i++) {
		if (!isStrictAuthoringRow(table.rows[i])) return false;
	}
	return true;
}

function isStrictAuthoringTableSnapshot(value: unknown): value is AuthoringTableSnapshot {
	if (!isPlainObject(value) || !isPlainObject(value.contract)) return false;
	const contract = value.contract;
	if (
		contract.name !== "unreal-authoring" ||
		keyCount(contract) !== 2 ||
		!isPlainObject(contract.version) ||
		keyCount(contract.version) !== 2 ||
		!isNonNegativeInt(contract.version.minor)
	) {
		return false;
	}
	const major = contract.version.major;
	if (major !== 1 && major !== 2) return false;
	if (
		(value.completeness !== "complete" && value.completeness !== "partial") ||
		!isStrictAuthoringAuthority(value.authority) ||
		!Array.isArray(value.diagnostics) ||
		!isPlainObject(value.table)
	) {
		return false;
	}
	for (let i = 0; i < value.diagnostics.length; i++) {
		if (!isStrictAuthoringDiagnostic(value.diagnostics[i])) return false;
	}
	if (major === 1) {
		return (
			keyCount(value) === 5 &&
			keyCount(value.table) === 5 &&
			isStrictAuthoringTableBase(value.table)
		);
	}
	if (keyCount(value) !== 7) return false;
	const producer = value.producer;
	if (
		!isPlainObject(producer) ||
		typeof producer.name !== "string" ||
		typeof producer.version !== "string" ||
		keyCount(producer) !== 2
	) {
		return false;
	}
	const fingerprint = value.fingerprint;
	if (!isPlainObject(fingerprint)) return false;
	if (fingerprint.status === "available") {
		if (
			fingerprint.algorithm !== "sha256" ||
			typeof fingerprint.value !== "string" ||
			!isNonNegativeInt(fingerprint.version) ||
			keyCount(fingerprint) !== 4
		) {
			return false;
		}
	} else if (fingerprint.status === "unavailable") {
		if (typeof fingerprint.reason !== "string" || keyCount(fingerprint) !== 2) return false;
	} else {
		return false;
	}
	const table = value.table;
	if (
		typeof table.packageName !== "string" ||
		!isPlainObject(table.schema) ||
		keyCount(table) !== 7
	) {
		return false;
	}
	const schema = table.schema;
	if (schema.status === "available") {
		if (
			(schema.source !== "saved_package" && schema.source !== "live_reflection") ||
			!Array.isArray(schema.fields) ||
			keyCount(schema) !== 3
		) {
			return false;
		}
		for (let i = 0; i < schema.fields.length; i++) {
			if (!isStrictAuthoringFieldDescriptor(schema.fields[i], 0)) return false;
		}
	} else if (schema.status === "unavailable") {
		if (typeof schema.reason !== "string" || keyCount(schema) !== 2) return false;
	} else {
		return false;
	}
	return isStrictAuthoringTableBase(table);
}

const decodeAuthoringTableSnapshotSchema = Schema.decodeUnknownEffect(AuthoringTableSnapshot);
export const decodeAuthoringTableSnapshot: typeof decodeAuthoringTableSnapshotSchema = (
	input,
	overrideOptions
) => {
	if (overrideOptions === undefined && isStrictAuthoringTableSnapshot(input)) {
		return Effect.succeed(input);
	}
	return decodeAuthoringTableSnapshotSchema(input, overrideOptions);
};

export const decodeAuthoringTableList = Schema.decodeUnknownEffect(AuthoringTableList);

const decodeAuthoringValueSchema = Schema.decodeUnknownEffect(AuthoringValue);
export const decodeAuthoringValue: typeof decodeAuthoringValueSchema = (input, overrideOptions) => {
	if (overrideOptions === undefined && isStrictAuthoringValue(input)) {
		return Effect.succeed(input);
	}
	return decodeAuthoringValueSchema(input, overrideOptions);
};

export const AuthoringCommand = Schema.Union([
	Schema.Struct({
		fieldName: Schema.String,
		kind: Schema.Literal("set_cell"),
		newValue: AuthoringValue,
		oldValue: AuthoringValue,
		rowId: Schema.String
	}),
	Schema.Struct({
		atIndex: NonNegativeInt,
		kind: Schema.Literal("add_row"),
		row: AuthoringRow
	}),
	Schema.Struct({
		atIndex: NonNegativeInt,
		kind: Schema.Literal("remove_row"),
		row: AuthoringRow
	}),
	Schema.Struct({
		kind: Schema.Literal("rename_row"),
		newName: Schema.String,
		oldName: Schema.String,
		rowId: Schema.String
	}),
	Schema.Struct({
		kind: Schema.Literal("reorder_rows"),
		newOrder: Schema.Array(Schema.String),
		oldOrder: Schema.Array(Schema.String)
	})
]).annotate({ identifier: "AuthoringCommand" });
export type AuthoringCommand = Schema.Schema.Type<typeof AuthoringCommand>;

const ApplyContract = Schema.Struct({
	name: Schema.Literal("unreal-authoring-apply"),
	version: Schema.Struct({
		major: Schema.Literal(1),
		minor: NonNegativeInt
	})
});

export const AuthoringApplyRequest = Schema.Struct({
	contract: ApplyContract,
	operationId: Schema.String,
	tables: Schema.Array(
		Schema.Struct({
			expectedFingerprint: Schema.String,
			objectPath: Schema.String
		})
	),
	commands: Schema.Array(
		Schema.Struct({
			body: AuthoringCommand,
			id: Schema.String,
			tableObjectPath: Schema.String
		})
	)
}).annotate({ identifier: "AuthoringApplyRequest" });
export type AuthoringApplyRequest = Schema.Schema.Type<typeof AuthoringApplyRequest>;

const AuthoringOperationError = Schema.Struct({
	code: Schema.String,
	commandId: Schema.optionalKey(Schema.String),
	message: Schema.String,
	objectPath: Schema.optionalKey(Schema.String),
	retrySafe: Schema.Boolean
});

export const AuthoringApplyResult = Schema.Struct({
	contract: ApplyContract,
	errors: Schema.Array(AuthoringOperationError),
	operationId: Schema.String,
	snapshots: Schema.Array(AuthoringTableSnapshot),
	status: Schema.Literals(["committed", "rolled_back", "rejected"])
}).annotate({ identifier: "AuthoringApplyResult" });
export type AuthoringApplyResult = Schema.Schema.Type<typeof AuthoringApplyResult>;

const SaveContract = Schema.Struct({
	name: Schema.Literal("unreal-authoring-save"),
	version: Schema.Struct({
		major: Schema.Literal(1),
		minor: NonNegativeInt
	})
});

export const AuthoringSaveRequest = Schema.Struct({
	contract: SaveContract,
	objectPaths: Schema.Array(Schema.String),
	requestId: Schema.String
}).annotate({ identifier: "AuthoringSaveRequest" });
export type AuthoringSaveRequest = Schema.Schema.Type<typeof AuthoringSaveRequest>;

export const AuthoringSaveResult = Schema.Struct({
	contract: SaveContract,
	packages: Schema.Array(
		Schema.Struct({
			message: Schema.optionalKey(Schema.String),
			objectPath: Schema.String,
			packageName: Schema.String,
			retrySafe: Schema.Boolean,
			status: Schema.Literals(["saved", "failed"])
		})
	),
	requestId: Schema.String,
	status: Schema.Literals(["complete", "partial", "failed"])
}).annotate({ identifier: "AuthoringSaveResult" });
export type AuthoringSaveResult = Schema.Schema.Type<typeof AuthoringSaveResult>;

export const decodeAuthoringApplyRequest = Schema.decodeUnknownEffect(AuthoringApplyRequest);
export const decodeAuthoringApplyResult = Schema.decodeUnknownEffect(AuthoringApplyResult);
export const decodeAuthoringSaveRequest = Schema.decodeUnknownEffect(AuthoringSaveRequest);
export const decodeAuthoringSaveResult = Schema.decodeUnknownEffect(AuthoringSaveResult);

export function makeAuthoringJsonSchema(contract: Schema.Top): Readonly<Record<string, unknown>> {
	const document = Schema.toJsonSchemaDocument(contract);
	const definitions = { ...document.definitions };
	if ("NonNegativeInt" in definitions) {
		definitions.NonNegativeInt = {
			type: "integer",
			description: "an integer",
			title: "int",
			minimum: 0
		};
	}
	return {
		$schema: "https://json-schema.org/draft/2020-12/schema",
		$defs: definitions,
		...document.schema
	};
}
