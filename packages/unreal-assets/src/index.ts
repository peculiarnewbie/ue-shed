import { execFile, spawn } from "node:child_process";
import { readdir } from "node:fs/promises";
import { join } from "node:path";
import { promisify } from "node:util";
import { recordUassetOperation } from "@ue-shed/observability";
import {
	decodeAuthoringTableSnapshot,
	decodeSavedAssetInspection,
	decodeSavedAssetInspectionError,
	SavedAssetDecodeError,
	SavedAssetInspectionError,
	type AuthoringTableSnapshot,
	type SavedAssetInspection
} from "@ue-shed/protocol";
import { Config, Context, Duration, Effect, Exit, Layer, Option, Schema } from "effect";

export {
	decodeSavedAssetInspection,
	SavedAssetDecodeError,
	SavedAssetInspection,
	SavedProperty,
	SavedPropertyValue
} from "@ue-shed/protocol";

const execFileAsync = promisify(execFile);
const MAX_OUTPUT_BYTES = 64 * 1024 * 1024;
const DEFAULT_TIMEOUT_MS = 30_000;
const DEFAULT_CATALOG_TIMEOUT_MS = 5 * 60_000;

export class AssetReaderError extends Schema.TaggedErrorClass<AssetReaderError>()(
	"AssetReaderError",
	{
		kind: Schema.Literals(["timeout", "process", "contract", "discovery"]),
		operation: Schema.Literals(["authoring", "catalog", "inspect", "discovery"]),
		message: Schema.String,
		retrySafe: Schema.Boolean,
		path: Schema.optional(Schema.String),
		exitCode: Schema.optional(Schema.Number),
		inspectionError: Schema.optionalKey(SavedAssetInspectionError)
	}
) {}

export interface AssetReaderOptions {
	readonly assetPath: string;
}

export interface SavedTableCatalogOptions {
	readonly cachePath?: string;
	readonly projectRoot: string;
	readonly concurrency?: number;
}

export interface AssetReaderConfiguration {
	readonly catalogTimeoutMs: number;
	readonly executable: string;
	readonly timeoutMs: number;
}

export interface AssetReaderShape {
	readonly catalogProgress?: () => Effect.Effect<SavedTableCatalogProgress>;
	readonly discoverAssets: (
		projectRoot: string
	) => Effect.Effect<readonly string[], AssetReaderError>;
	readonly discoverTables: (
		options: SavedTableCatalogOptions
	) => Effect.Effect<SavedTableCatalog, AssetReaderError>;
	readonly readAsset: (
		assetPath: string
	) => Effect.Effect<SavedAssetInspection, AssetReaderError>;
	readonly readTable: (
		assetPath: string
	) => Effect.Effect<AuthoringTableSnapshot, AssetReaderError>;
	readonly source: () => Effect.Effect<"configured" | "path">;
}

export class AssetReader extends Context.Service<AssetReader, AssetReaderShape>()(
	"@ue-shed/unreal-assets/AssetReader"
) {}

interface ProcessFailure {
	readonly code?: number | string;
	readonly killed?: boolean;
	readonly stdout?: string;
	readonly stderr?: string;
	readonly message?: string;
}

export const SavedAssetCatalogInspection = Schema.Struct({
	assets: Schema.Array(
		Schema.Struct({
			kind: Schema.String,
			object_path: Schema.String,
			parent_tables: Schema.Array(Schema.String).pipe(
				Schema.withDecodingDefaultKey(Effect.succeed([]))
			),
			row_struct: Schema.optional(Schema.String)
		})
	),
	decode_errors: Schema.Array(SavedAssetDecodeError).pipe(
		Schema.withDecodingDefaultKey(Effect.succeed([]))
	),
	package: Schema.Struct({ name: Schema.String }),
	path: Schema.String,
	schema_version: Schema.Literal(7),
	status: Schema.Literals(["ok", "partial"])
});
export type SavedAssetCatalogInspection = Schema.Schema.Type<typeof SavedAssetCatalogInspection>;

export const SavedTableDescriptor = Schema.Struct({
	assetPath: Schema.String,
	authority: Schema.Struct({ kind: Schema.Literal("project_files"), packageName: Schema.String }),
	completeness: Schema.Literals(["complete", "partial"]),
	kind: Schema.Literals(["data_table", "composite_data_table"]),
	objectPath: Schema.String,
	parentTables: Schema.Array(Schema.String),
	rowStruct: Schema.String,
	schema: Schema.Struct({ reason: Schema.String, status: Schema.Literal("unavailable") })
});
export type SavedTableDescriptor = Schema.Schema.Type<typeof SavedTableDescriptor>;

export const SavedTableCatalog = Schema.Struct({
	diagnostics: Schema.Array(
		Schema.Struct({
			code: Schema.String,
			message: Schema.String,
			path: Schema.String,
			retrySafe: Schema.Boolean
		})
	),
	projectRoot: Schema.String,
	scannedAssets: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)),
	tables: Schema.Array(SavedTableDescriptor)
});
export type SavedTableCatalog = Schema.Schema.Type<typeof SavedTableCatalog>;

export const SavedTableCatalogProgress = Schema.Struct({
	cacheHits: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)),
	phase: Schema.Literals(["idle", "enumerating", "scanning", "writing_cache", "ready", "failed"]),
	processedAssets: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)),
	tablesFound: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)),
	totalAssets: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0))
});
export type SavedTableCatalogProgress = Schema.Schema.Type<typeof SavedTableCatalogProgress>;

interface CatalogProgressStore {
	current: SavedTableCatalogProgress;
}

const idleCatalogProgress = (): SavedTableCatalogProgress => ({
	cacheHits: 0,
	phase: "idle",
	processedAssets: 0,
	tablesFound: 0,
	totalAssets: 0
});

export const decodeSavedAssetCatalogInspection = Schema.decodeUnknownEffect(
	SavedAssetCatalogInspection
);

export function savedTableDescriptorsFromInspection(
	inspection: SavedAssetCatalogInspection
): readonly SavedTableDescriptor[] {
	return inspection.assets.flatMap((asset): SavedTableDescriptor[] => {
		if (asset.kind !== "DataTable" && asset.kind !== "CompositeDataTable") return [];
		return [
			{
				assetPath: inspection.path,
				authority: { kind: "project_files", packageName: inspection.package.name },
				completeness: inspection.status === "partial" ? "partial" : "complete",
				kind: asset.kind === "DataTable" ? "data_table" : "composite_data_table",
				objectPath: asset.object_path,
				parentTables: asset.parent_tables,
				rowStruct: asset.row_struct ?? "",
				schema: {
					reason: "Saved row-structure schema has not been resolved for this table.",
					status: "unavailable"
				}
			}
		];
	});
}

interface ResolvedAssetReaderConfiguration extends AssetReaderConfiguration {
	readonly source: "configured" | "path";
}

interface UassetTraceEvent {
	readonly event: "uasset_trace";
	readonly operation: string;
	readonly readMs: number;
	readonly parseHeaderMs: number;
	readonly decodeExportsMs: number;
	readonly serializeMs: number;
	readonly inputBytes: number;
	readonly outputBytes: number;
	readonly exportCount: number;
	readonly rowCount: number;
}

interface UassetCatalogTraceEvent {
	readonly event: "uasset_catalog_trace";
	readonly operation: string;
	readonly enumerateMs: number;
	readonly scanMs: number;
	readonly writeCacheMs: number;
	readonly serializeMs: number;
	readonly scannedAssets: number;
	readonly cacheHits: number;
	readonly tablesFound: number;
	readonly outputBytes: number;
}

interface ReaderProcessOutput {
	readonly exitCode: number;
	readonly payloadBytes: number;
	readonly stdout: string;
	readonly trace?: UassetTraceEvent;
}

interface CatalogProcessOutput {
	readonly payloadBytes: number;
	readonly stdout: string;
	readonly trace?: UassetCatalogTraceEvent;
}

function isFiniteNumber(value: unknown): value is number {
	return typeof value === "number" && Number.isFinite(value);
}

function parseTraceLine(line: string): UassetTraceEvent | undefined {
	const trimmed = line.trim();
	if (!trimmed.startsWith("{") || !trimmed.includes('"uasset_trace"')) return undefined;
	try {
		const parsed = JSON.parse(trimmed) as Record<string, unknown>;
		if (
			parsed.event === "uasset_trace" &&
			typeof parsed.operation === "string" &&
			isFiniteNumber(parsed.readMs) &&
			isFiniteNumber(parsed.parseHeaderMs) &&
			isFiniteNumber(parsed.decodeExportsMs) &&
			isFiniteNumber(parsed.serializeMs) &&
			isFiniteNumber(parsed.inputBytes) &&
			isFiniteNumber(parsed.outputBytes) &&
			isFiniteNumber(parsed.exportCount) &&
			isFiniteNumber(parsed.rowCount)
		) {
			return parsed as unknown as UassetTraceEvent;
		}
	} catch {
		// Ignore non-JSON stderr diagnostics.
	}
	return undefined;
}

function parseTraceFromStderr(stderr: string | undefined): UassetTraceEvent | undefined {
	if (!stderr) return undefined;
	for (const line of stderr.split(/\r?\n/)) {
		const parsed = parseTraceLine(line);
		if (parsed !== undefined) return parsed;
	}
	return undefined;
}

function parseCatalogTraceLine(line: string): UassetCatalogTraceEvent | undefined {
	const trimmed = line.trim();
	if (!trimmed.startsWith("{") || !trimmed.includes('"uasset_catalog_trace"')) return undefined;
	try {
		const parsed = JSON.parse(trimmed) as Record<string, unknown>;
		if (
			parsed.event === "uasset_catalog_trace" &&
			typeof parsed.operation === "string" &&
			isFiniteNumber(parsed.enumerateMs) &&
			isFiniteNumber(parsed.scanMs) &&
			isFiniteNumber(parsed.writeCacheMs) &&
			isFiniteNumber(parsed.serializeMs) &&
			isFiniteNumber(parsed.scannedAssets) &&
			isFiniteNumber(parsed.cacheHits) &&
			isFiniteNumber(parsed.tablesFound) &&
			isFiniteNumber(parsed.outputBytes)
		) {
			return parsed as unknown as UassetCatalogTraceEvent;
		}
	} catch {
		// Ignore non-JSON stderr diagnostics.
	}
	return undefined;
}

function invokeReader(
	configuration: AssetReaderConfiguration,
	assetPath: string,
	operation: "authoring" | "inspect"
): Effect.Effect<ReaderProcessOutput, AssetReaderError> {
	const args = [operation, assetPath, "--format", "json", "--trace-stderr"];
	return Effect.tryPromise({
		try: async (signal): Promise<ReaderProcessOutput> => {
			try {
				const result = await execFileAsync(configuration.executable, args, {
					encoding: "utf8",
					maxBuffer: MAX_OUTPUT_BYTES,
					signal,
					timeout: configuration.timeoutMs,
					windowsHide: true
				});
				const trace = parseTraceFromStderr(result.stderr);
				return {
					exitCode: 0,
					payloadBytes: trace?.outputBytes ?? Buffer.byteLength(result.stdout, "utf8"),
					stdout: result.stdout,
					...(trace !== undefined ? { trace } : {})
				};
			} catch (cause) {
				const failure = cause as ProcessFailure;
				if (failure.code === 6 && failure.stdout) {
					const trace = parseTraceFromStderr(failure.stderr);
					return {
						exitCode: 6,
						payloadBytes:
							trace?.outputBytes ?? Buffer.byteLength(failure.stdout, "utf8"),
						stdout: failure.stdout,
						...(trace !== undefined ? { trace } : {})
					};
				}
				throw cause;
			}
		},
		catch: (cause) => cause as ProcessFailure
	}).pipe(
		Effect.tap((output) =>
			Effect.annotateCurrentSpan({
				"uasset.exit_code": output.exitCode,
				"uasset.stdout_bytes": output.payloadBytes,
				...(output.trace !== undefined
					? {
							"uasset.rust.decode_exports_ms": output.trace.decodeExportsMs,
							"uasset.rust.export_count": output.trace.exportCount,
							"uasset.rust.input_bytes": output.trace.inputBytes,
							"uasset.rust.output_bytes": output.trace.outputBytes,
							"uasset.rust.parse_header_ms": output.trace.parseHeaderMs,
							"uasset.rust.read_ms": output.trace.readMs,
							"uasset.rust.row_count": output.trace.rowCount,
							"uasset.rust.serialize_ms": output.trace.serializeMs
						}
					: {})
			})
		),
		Effect.catch((failure) => {
			const timedOut = failure.killed === true || failure.code === "ETIMEDOUT";
			const stderr = failure.stderr?.trim();
			const processError = {
				operation,
				message: timedOut
					? `Asset reader timed out after ${configuration.timeoutMs}ms`
					: stderr || failure.message || "Asset reader failed",
				path: assetPath,
				retrySafe: timedOut,
				...(typeof failure.code === "number" ? { exitCode: failure.code } : {})
			};
			if (timedOut || operation !== "inspect" || !stderr?.startsWith("{")) {
				return Effect.fail(
					new AssetReaderError({
						...processError,
						kind: timedOut ? "timeout" : "process"
					})
				);
			}
			return decodeOutput({
				assetPath,
				operation,
				output: stderr,
				payloadBytes: Buffer.byteLength(stderr, "utf8"),
				decode: decodeSavedAssetInspectionError
			}).pipe(
				Effect.flatMap((inspectionError) =>
					Effect.fail(
						new AssetReaderError({
							...processError,
							kind: "process",
							message: inspectionError.message,
							inspectionError
						})
					)
				)
			);
		}),
		Effect.tapError((error) =>
			Effect.annotateCurrentSpan({
				"uasset.error_kind": error.kind,
				...(error.exitCode !== undefined ? { "uasset.exit_code": error.exitCode } : {})
			})
		),
		Effect.withSpan("unreal_assets.process.exec", {
			attributes: { "uasset.operation": operation }
		})
	);
}

function invokeCatalogReader(
	configuration: AssetReaderConfiguration,
	options: SavedTableCatalogOptions,
	progress: CatalogProgressStore
): Effect.Effect<CatalogProcessOutput, AssetReaderError> {
	const concurrency = Math.max(1, options.concurrency ?? 8);
	const args = [
		"catalog",
		options.projectRoot,
		"--format",
		"json",
		"--concurrency",
		String(concurrency),
		"--trace-stderr"
	];
	if (options.cachePath !== undefined) args.push("--cache", options.cachePath);
	return Effect.tryPromise({
		try: (signal) =>
			new Promise<CatalogProcessOutput>((resolvePromise, rejectPromise) => {
				progress.current = { ...idleCatalogProgress(), phase: "enumerating" };
				const child = spawn(configuration.executable, args, {
					signal,
					timeout: configuration.catalogTimeoutMs,
					windowsHide: true
				});
				let stdout = "";
				let stdoutBytes = 0;
				let stderr = "";
				let stderrLine = "";
				let trace: UassetCatalogTraceEvent | undefined;
				let settled = false;
				const rejectOnce = (failure: ProcessFailure) => {
					if (settled) return;
					settled = true;
					progress.current = { ...progress.current, phase: "failed" };
					rejectPromise(failure);
				};
				const consumeProgressLine = (line: string) => {
					if (line.trim().length === 0) return;
					const parsedTrace = parseCatalogTraceLine(line);
					if (parsedTrace !== undefined) {
						trace = parsedTrace;
						return;
					}
					try {
						const input = JSON.parse(line) as unknown;
						const decoded =
							Schema.decodeUnknownOption(SavedTableCatalogProgress)(input);
						if (Option.isSome(decoded)) {
							progress.current = decoded.value;
							return;
						}
					} catch {
						// Preserve non-progress stderr below as the process diagnostic.
					}
					stderr += `${line}\n`;
				};
				child.stdout.setEncoding("utf8");
				child.stderr.setEncoding("utf8");
				child.stdout.on("data", (chunk: string) => {
					stdoutBytes += Buffer.byteLength(chunk, "utf8");
					if (stdoutBytes > MAX_OUTPUT_BYTES) {
						child.kill();
						rejectOnce({ message: "Asset catalog output exceeded 64 MiB" });
						return;
					}
					stdout += chunk;
				});
				child.stderr.on("data", (chunk: string) => {
					stderrLine += chunk;
					const lines = stderrLine.split(/\r?\n/);
					stderrLine = lines.pop() ?? "";
					for (const line of lines) consumeProgressLine(line);
				});
				child.once("error", (cause) => rejectOnce({ message: cause.message }));
				child.once("close", (code, childSignal) => {
					if (stderrLine.length > 0) consumeProgressLine(stderrLine);
					if (settled) return;
					settled = true;
					if (code === 0) {
						progress.current = { ...progress.current, phase: "ready" };
						resolvePromise({
							payloadBytes: trace?.outputBytes ?? stdoutBytes,
							stdout,
							...(trace !== undefined ? { trace } : {})
						});
					} else {
						progress.current = { ...progress.current, phase: "failed" };
						rejectPromise({
							...(typeof code === "number" ? { code } : {}),
							killed: childSignal !== null,
							message: `Asset catalog exited ${code ?? childSignal ?? "without a status"}`,
							stderr
						});
					}
				});
			}),
		catch: (cause) => {
			const failure = cause as ProcessFailure;
			const timedOut = failure.killed === true || failure.code === "ETIMEDOUT";
			return new AssetReaderError({
				kind: timedOut ? "timeout" : "process",
				operation: "catalog",
				message: timedOut
					? `Asset catalog timed out after ${configuration.catalogTimeoutMs}ms`
					: failure.stderr?.trim() || failure.message || "Asset catalog failed",
				path: options.projectRoot,
				retrySafe: timedOut,
				...(typeof failure.code === "number" ? { exitCode: failure.code } : {})
			});
		}
	}).pipe(
		Effect.tap((output) =>
			Effect.annotateCurrentSpan({
				"uasset.exit_code": 0,
				"uasset.stdout_bytes": output.payloadBytes,
				...(output.trace !== undefined
					? {
							"uasset.rust.cache_hits": output.trace.cacheHits,
							"uasset.rust.enumerate_ms": output.trace.enumerateMs,
							"uasset.rust.output_bytes": output.trace.outputBytes,
							"uasset.rust.scan_ms": output.trace.scanMs,
							"uasset.rust.scanned_assets": output.trace.scannedAssets,
							"uasset.rust.serialize_ms": output.trace.serializeMs,
							"uasset.rust.tables_found": output.trace.tablesFound,
							"uasset.rust.write_cache_ms": output.trace.writeCacheMs
						}
					: {})
			})
		),
		Effect.tapError((error) =>
			Effect.annotateCurrentSpan({
				"uasset.error_kind": error.kind,
				...(error.exitCode !== undefined ? { "uasset.exit_code": error.exitCode } : {})
			})
		),
		Effect.withSpan("unreal_assets.process.exec", {
			attributes: { "uasset.concurrency": concurrency, "uasset.operation": "catalog" }
		})
	);
}

function decodeOutput<A>(options: {
	readonly assetPath: string;
	readonly operation: "authoring" | "catalog" | "inspect";
	readonly output: string;
	readonly payloadBytes: number;
	readonly decode: (input: unknown) => Effect.Effect<A, unknown>;
}): Effect.Effect<A, AssetReaderError> {
	return Effect.try({
		try: () => JSON.parse(options.output) as unknown,
		catch: (cause) =>
			new AssetReaderError({
				kind: "contract",
				operation: options.operation,
				message: `Invalid ${options.operation} output: ${String(cause)}`,
				path: options.assetPath,
				retrySafe: false
			})
	}).pipe(
		Effect.withSpan("unreal_assets.json.parse", {
			attributes: {
				"uasset.operation": options.operation,
				"uasset.stdout_bytes": options.payloadBytes
			}
		}),
		Effect.flatMap((input) =>
			options.decode(input).pipe(
				Effect.mapError(
					(cause) =>
						new AssetReaderError({
							kind: "contract",
							operation: options.operation,
							message: `Invalid ${options.operation} output: ${String(cause)}`,
							path: options.assetPath,
							retrySafe: false
						})
				),
				Effect.withSpan("unreal_assets.schema.decode", {
					attributes: { "uasset.operation": options.operation }
				})
			)
		)
	);
}

function readSavedTableWith(
	configuration: ResolvedAssetReaderConfiguration,
	assetPath: string
): Effect.Effect<AuthoringTableSnapshot, AssetReaderError> {
	return Effect.gen(function* () {
		const started = yield* Effect.clockWith((clock) => clock.currentTimeMillis);
		let payloadBytes = 0;
		const exit = yield* Effect.exit(
			invokeReader(configuration, assetPath, "authoring").pipe(
				Effect.flatMap((processOutput) => {
					payloadBytes = processOutput.payloadBytes;
					return decodeOutput({
						assetPath,
						operation: "authoring",
						output: processOutput.stdout,
						payloadBytes: processOutput.payloadBytes,
						decode: decodeAuthoringTableSnapshot
					});
				})
			)
		);
		const finished = yield* Effect.clockWith((clock) => clock.currentTimeMillis);
		const durationMs = Math.max(0, finished - started);
		if (Exit.isSuccess(exit)) {
			const snapshot = exit.value;
			const outcome = snapshot.completeness === "partial" ? "partial" : "ok";
			yield* Effect.annotateCurrentSpan({
				"uasset.completeness": snapshot.completeness,
				"uasset.diagnostic_count": snapshot.diagnostics.length,
				"uasset.row_count": snapshot.table.rows.length
			});
			yield* recordUassetOperation({
				decodeErrors: snapshot.diagnostics.length,
				durationMs,
				operation: "authoring",
				outcome,
				payloadBytes
			});
			return snapshot;
		}
		yield* recordUassetOperation({
			durationMs,
			operation: "authoring",
			outcome: "error",
			payloadBytes
		});
		return yield* exit;
	}).pipe(
		Effect.withSpan("unreal_assets.read_table", {
			attributes: {
				"uasset.operation": "authoring",
				"uasset.reader_source": configuration.source
			}
		})
	);
}

function readSavedAssetWith(
	configuration: ResolvedAssetReaderConfiguration,
	assetPath: string
): Effect.Effect<SavedAssetInspection, AssetReaderError> {
	return Effect.gen(function* () {
		const started = yield* Effect.clockWith((clock) => clock.currentTimeMillis);
		let payloadBytes = 0;
		const exit = yield* Effect.exit(
			invokeReader(configuration, assetPath, "inspect").pipe(
				Effect.flatMap((processOutput) => {
					payloadBytes = processOutput.payloadBytes;
					return decodeOutput({
						assetPath,
						operation: "inspect",
						output: processOutput.stdout,
						payloadBytes: processOutput.payloadBytes,
						decode: decodeSavedAssetInspection
					});
				})
			)
		);
		const finished = yield* Effect.clockWith((clock) => clock.currentTimeMillis);
		const durationMs = Math.max(0, finished - started);
		if (Exit.isSuccess(exit)) {
			const inspection = exit.value;
			yield* Effect.annotateCurrentSpan({
				"uasset.asset_count": inspection.assets.length,
				"uasset.decode_error_count": inspection.decode_errors.length,
				"uasset.status": inspection.status
			});
			yield* recordUassetOperation({
				decodeErrors: inspection.decode_errors.length,
				durationMs,
				operation: "inspect",
				outcome: inspection.status,
				payloadBytes
			});
			return inspection;
		}
		yield* recordUassetOperation({
			durationMs,
			operation: "inspect",
			outcome: "error",
			payloadBytes
		});
		return yield* exit;
	}).pipe(
		Effect.withSpan("unreal_assets.read_asset", {
			attributes: {
				"uasset.operation": "inspect",
				"uasset.reader_source": configuration.source
			}
		})
	);
}

function discoverSavedAssetsWith(projectRoot: string): Effect.Effect<string[], AssetReaderError> {
	const contentRoot = join(projectRoot, "Content");
	return Effect.gen(function* () {
		const started = yield* Effect.clockWith((clock) => clock.currentTimeMillis);
		const exit = yield* Effect.exit(
			Effect.tryPromise({
				try: async () => {
					const found: string[] = [];
					const visit = async (directory: string): Promise<void> => {
						const entries = await readdir(directory, { withFileTypes: true });
						entries.sort((left, right) => left.name.localeCompare(right.name));
						for (const entry of entries) {
							const path = join(directory, entry.name);
							if (entry.isDirectory()) await visit(path);
							else if (entry.isFile() && entry.name.endsWith(".uasset")) {
								found.push(path);
							}
						}
					};
					await visit(contentRoot);
					return found;
				},
				catch: (cause) =>
					new AssetReaderError({
						kind: "discovery",
						operation: "discovery",
						message: `Could not discover saved assets: ${String(cause)}`,
						path: contentRoot,
						retrySafe: true
					})
			})
		);
		const finished = yield* Effect.clockWith((clock) => clock.currentTimeMillis);
		const durationMs = Math.max(0, finished - started);
		if (Exit.isSuccess(exit)) {
			yield* Effect.annotateCurrentSpan({ "uasset.asset_count": exit.value.length });
			yield* recordUassetOperation({
				durationMs,
				operation: "discovery",
				outcome: "ok"
			});
			return exit.value;
		}
		yield* recordUassetOperation({
			durationMs,
			operation: "discovery",
			outcome: "error"
		});
		return yield* exit;
	}).pipe(
		Effect.withSpan("unreal_assets.discover_saved_assets", {
			attributes: { "uasset.operation": "discovery" }
		})
	);
}

function discoverSavedTablesWith(
	configuration: ResolvedAssetReaderConfiguration,
	options: SavedTableCatalogOptions,
	progress: CatalogProgressStore
): Effect.Effect<SavedTableCatalog, AssetReaderError> {
	return Effect.gen(function* () {
		const started = yield* Effect.clockWith((clock) => clock.currentTimeMillis);
		let payloadBytes = 0;
		const exit = yield* Effect.exit(
			invokeCatalogReader(configuration, options, progress).pipe(
				Effect.flatMap((processOutput) => {
					payloadBytes = processOutput.payloadBytes;
					return decodeOutput({
						assetPath: options.projectRoot,
						operation: "catalog",
						output: processOutput.stdout,
						payloadBytes: processOutput.payloadBytes,
						decode: Schema.decodeUnknownEffect(SavedTableCatalog)
					});
				})
			)
		);
		const finished = yield* Effect.clockWith((clock) => clock.currentTimeMillis);
		const durationMs = Math.max(0, finished - started);
		if (Exit.isSuccess(exit)) {
			const catalog = exit.value;
			const outcome = catalog.diagnostics.length > 0 ? "partial" : "ok";
			yield* Effect.annotateCurrentSpan({
				"uasset.diagnostic_count": catalog.diagnostics.length,
				"uasset.scanned_assets": catalog.scannedAssets,
				"uasset.table_count": catalog.tables.length
			});
			yield* recordUassetOperation({
				decodeErrors: catalog.diagnostics.length,
				durationMs,
				operation: "catalog",
				outcome,
				payloadBytes
			});
			return catalog;
		}
		yield* recordUassetOperation({
			durationMs,
			operation: "catalog",
			outcome: "error",
			payloadBytes
		});
		return yield* exit;
	}).pipe(
		Effect.withSpan("unreal_assets.discover_saved_tables", {
			attributes: {
				"uasset.operation": "catalog",
				"uasset.reader_source": configuration.source,
				"unreal.project_root": options.projectRoot
			}
		})
	);
}

function makeAssetReader(
	configuration: ResolvedAssetReaderConfiguration,
	progress: CatalogProgressStore
): AssetReaderShape {
	const catalogProgress = Effect.fn("AssetReader.catalogProgress")(() =>
		Effect.sync(() => progress.current)
	);
	const discoverAssets = Effect.fn("AssetReader.discoverAssets")(function* (projectRoot: string) {
		return yield* discoverSavedAssetsWith(projectRoot);
	});
	const readAsset = Effect.fn("AssetReader.readAsset")(function* (assetPath: string) {
		return yield* readSavedAssetWith(configuration, assetPath);
	});
	const readTable = Effect.fn("AssetReader.readTable")(function* (assetPath: string) {
		return yield* readSavedTableWith(configuration, assetPath);
	});
	const discoverTables = Effect.fn("AssetReader.discoverTables")(function* (
		options: SavedTableCatalogOptions
	) {
		return yield* discoverSavedTablesWith(configuration, options, progress);
	});
	const source = Effect.fn("AssetReader.source")(() => Effect.succeed(configuration.source));
	return AssetReader.of({
		catalogProgress,
		discoverAssets,
		discoverTables,
		readAsset,
		readTable,
		source
	});
}

export function assetReaderLayer(
	configuration: Partial<AssetReaderConfiguration> = {}
): Layer.Layer<AssetReader> {
	return Layer.sync(AssetReader, () =>
		makeAssetReader(
			{
				catalogTimeoutMs: configuration.catalogTimeoutMs ?? DEFAULT_CATALOG_TIMEOUT_MS,
				executable: configuration.executable ?? "uasset",
				source: configuration.executable === undefined ? "path" : "configured",
				timeoutMs: configuration.timeoutMs ?? DEFAULT_TIMEOUT_MS
			},
			{ current: idleCatalogProgress() }
		)
	);
}

const readerExecutable = Config.option(Config.string("UE_SHED_UASSET_EXECUTABLE"));
const readerTimeout = Config.duration("UE_SHED_UASSET_TIMEOUT").pipe(
	Config.withDefault(Duration.millis(DEFAULT_TIMEOUT_MS))
);
const readerCatalogTimeout = Config.duration("UE_SHED_UASSET_CATALOG_TIMEOUT").pipe(
	Config.withDefault(Duration.millis(DEFAULT_CATALOG_TIMEOUT_MS))
);

export const AssetReaderLive = Layer.effect(
	AssetReader,
	Effect.gen(function* () {
		const executable = yield* readerExecutable;
		return makeAssetReader(
			{
				catalogTimeoutMs: Duration.toMillis(yield* readerCatalogTimeout),
				executable: Option.getOrElse(executable, () => "uasset"),
				source: Option.isSome(executable) ? "configured" : "path",
				timeoutMs: Duration.toMillis(yield* readerTimeout)
			},
			{ current: idleCatalogProgress() }
		);
	})
);

export function makeAssetReaderTestLayer(service: AssetReaderShape): Layer.Layer<AssetReader> {
	return Layer.succeed(
		AssetReader,
		AssetReader.of({
			catalogProgress:
				service.catalogProgress ?? (() => Effect.succeed(idleCatalogProgress())),
			...service
		})
	);
}

export function readSavedTable(
	options: AssetReaderOptions
): Effect.Effect<AuthoringTableSnapshot, AssetReaderError, AssetReader> {
	return Effect.flatMap(AssetReader, (reader) => reader.readTable(options.assetPath));
}

export function readSavedAsset(
	options: AssetReaderOptions
): Effect.Effect<SavedAssetInspection, AssetReaderError, AssetReader> {
	return Effect.flatMap(AssetReader, (reader) => reader.readAsset(options.assetPath));
}

export function discoverSavedAssets(
	projectRoot: string
): Effect.Effect<readonly string[], AssetReaderError, AssetReader> {
	return Effect.flatMap(AssetReader, (reader) => reader.discoverAssets(projectRoot));
}

export function discoverSavedTables(
	options: SavedTableCatalogOptions
): Effect.Effect<SavedTableCatalog, AssetReaderError, AssetReader> {
	return Effect.flatMap(AssetReader, (reader) => reader.discoverTables(options));
}

export function getAssetReaderSource(): Effect.Effect<"configured" | "path", never, AssetReader> {
	return Effect.flatMap(AssetReader, (reader) => reader.source());
}
