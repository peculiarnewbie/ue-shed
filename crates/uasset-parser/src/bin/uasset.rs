use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, UNIX_EPOCH};

#[path = "uasset/streaming.rs"]
mod streaming;

use serde::{Deserialize, Serialize};
use uasset_parser::asset::{
    AssetDecodeContext, AssetErrorKind, DecodedAsset, EnumCppForm, decode_export,
};
use uasset_parser::asset::{
    COMPOSITE_DATATABLE_CLASS, DATATABLE_CLASS, PRIMARY_DATA_ASSET_CLASS, SKELETON_CLASS,
    USERDEFINEDENUM_CLASS, USERDEFINEDSTRUCT_CLASS,
};
use uasset_parser::package::{PackageError, PackageErrorKind, PackageIndex, TableLocation};
use uasset_parser::property::{PropertyRecord, PropertyValue, RawReason};
use uasset_parser::schema::{ClassSchema, SchemaProvider, StructSchema};
use uasset_parser::{ArchiveLimits, Package, PackageSummary};

const CATALOG_SCHEMA_VERSION: u32 = 7;
const LEGACY_ERROR_SCHEMA_VERSION: u32 = 7;
const INSPECTION_SCHEMA_VERSION: u32 = 8;
const EXIT_SUCCESS: u8 = 0;
const EXIT_MALFORMED: u8 = 2;
const EXIT_UNSUPPORTED: u8 = 3;
const EXIT_IO: u8 = 4;
const EXIT_INTERNAL: u8 = 5;
const EXIT_PARTIAL: u8 = 6;
const EXIT_RESOURCE_LIMIT: u8 = 7;
const EXIT_USAGE: u8 = 64;
const CATALOG_CACHE_VERSION: u32 = 1;
const HEADER_PROBE_BYTES: usize = 4 * 1024;
const MAX_SUMMARY_BYTES: usize = 64 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024 * 1024;
const PROGRESS_INTERVAL: usize = 1_000;

fn main() -> ExitCode {
    ExitCode::from(run(env::args_os().skip(1).collect()))
}

fn run(arguments: Vec<OsString>) -> u8 {
    match Command::parse(arguments) {
        Ok(Command::Help) => write_stdout(HELP.as_bytes()),
        Ok(Command::Version) => {
            write_stdout(format!("uasset {}\n", env!("CARGO_PKG_VERSION")).as_bytes())
        }
        Ok(Command::Inspect(options)) => inspect(&options),
        Ok(Command::Authoring(options)) => authoring(&options),
        Ok(Command::Catalog(options)) => catalog(&options),
        Err(error) => {
            eprintln!("uasset: {error}\n\n{USAGE}");
            EXIT_USAGE
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OutputFormat {
    Text,
    Json,
}

#[derive(Debug, Eq, PartialEq)]
struct InspectOptions {
    input: Input,
    format: OutputFormat,
    max_input_bytes: usize,
    trace_stderr: bool,
}

#[derive(Debug, Eq, PartialEq)]
struct CatalogOptions {
    cache: Option<PathBuf>,
    project_root: PathBuf,
    format: OutputFormat,
    concurrency: usize,
    trace_stderr: bool,
}

#[derive(Debug, Eq, PartialEq)]
enum Input {
    File(PathBuf),
    Stdin,
}

impl Input {
    fn display_name(&self) -> String {
        match self {
            Self::File(path) => path.to_string_lossy().into_owned(),
            Self::Stdin => "-".to_owned(),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
enum Command {
    Inspect(InspectOptions),
    Authoring(InspectOptions),
    Catalog(CatalogOptions),
    Help,
    Version,
}

impl Command {
    fn parse(arguments: Vec<OsString>) -> Result<Self, String> {
        let mut arguments = arguments.into_iter();
        let Some(command) = arguments.next() else {
            return Err("missing command".to_owned());
        };
        match command.to_str() {
            Some("inspect") => Self::parse_inspect(arguments.collect()),
            Some("authoring") => match Self::parse_inspect(arguments.collect())? {
                Self::Inspect(options) => Ok(Self::Authoring(options)),
                _ => unreachable!("parse_inspect only returns Inspect"),
            },
            Some("catalog") => Self::parse_catalog(arguments.collect()),
            Some("-h" | "--help" | "help") => {
                reject_trailing_arguments(arguments)?;
                Ok(Self::Help)
            }
            Some("-V" | "--version" | "version") => {
                reject_trailing_arguments(arguments)?;
                Ok(Self::Version)
            }
            Some(command) => Err(format!("unknown command {command:?}")),
            None => Err("command is not valid UTF-8".to_owned()),
        }
    }

    fn parse_inspect(arguments: Vec<OsString>) -> Result<Self, String> {
        let mut format = OutputFormat::Text;
        let mut max_input_bytes = ArchiveLimits::default().max_allocation_bytes;
        let mut trace_stderr = false;
        let mut input = None;
        let mut index = 0;
        while index < arguments.len() {
            let argument = &arguments[index];
            match argument.to_str() {
                Some("--format") => {
                    index += 1;
                    let value = arguments
                        .get(index)
                        .ok_or_else(|| "--format requires text or json".to_owned())?;
                    format = parse_format(value)?;
                }
                Some(value) if value.starts_with("--format=") => {
                    format = parse_format(OsString::from(&value["--format=".len()..]).as_os_str())?;
                }
                Some("--max-input-bytes") => {
                    index += 1;
                    max_input_bytes =
                        parse_input_limit(arguments.get(index).and_then(|v| v.to_str()))?;
                }
                Some(value) if value.starts_with("--max-input-bytes=") => {
                    max_input_bytes =
                        parse_input_limit(Some(&value["--max-input-bytes=".len()..]))?;
                }
                Some("--trace-stderr") => {
                    trace_stderr = true;
                }
                Some("-h" | "--help") => {
                    return Err("use uasset help for command usage".to_owned());
                }
                Some(value) if value.starts_with('-') && value != "-" => {
                    return Err(format!("unknown inspect option {value:?}"));
                }
                _ if input.is_some() => {
                    return Err("inspect accepts exactly one input".to_owned());
                }
                Some("-") => input = Some(Input::Stdin),
                _ => input = Some(Input::File(PathBuf::from(argument))),
            }
            index += 1;
        }
        Ok(Self::Inspect(InspectOptions {
            input: input.ok_or_else(|| "inspect requires a file path or -".to_owned())?,
            format,
            max_input_bytes,
            trace_stderr,
        }))
    }

    fn parse_catalog(arguments: Vec<OsString>) -> Result<Self, String> {
        let mut cache = None;
        let mut format = OutputFormat::Json;
        let mut concurrency = std::thread::available_parallelism().map_or(4, usize::from);
        let mut trace_stderr = false;
        let mut project_root = None;
        let mut index = 0;
        while index < arguments.len() {
            let argument = &arguments[index];
            match argument.to_str() {
                Some("--format") => {
                    index += 1;
                    let value = arguments
                        .get(index)
                        .ok_or_else(|| "--format requires json".to_owned())?;
                    format = parse_format(value)?;
                }
                Some(value) if value.starts_with("--format=") => {
                    format = parse_format(OsString::from(&value["--format=".len()..]).as_os_str())?;
                }
                Some("--concurrency") => {
                    index += 1;
                    let value = arguments
                        .get(index)
                        .ok_or_else(|| "--concurrency requires a positive integer".to_owned())?;
                    concurrency = parse_concurrency(value)?;
                }
                Some("--cache") => {
                    index += 1;
                    let value = arguments
                        .get(index)
                        .ok_or_else(|| "--cache requires a file path".to_owned())?;
                    cache = Some(PathBuf::from(value));
                }
                Some(value) if value.starts_with("--cache=") => {
                    cache = Some(PathBuf::from(&value["--cache=".len()..]));
                }
                Some(value) if value.starts_with("--concurrency=") => {
                    concurrency = parse_concurrency(
                        OsString::from(&value["--concurrency=".len()..]).as_os_str(),
                    )?;
                }
                Some("--trace-stderr") => {
                    trace_stderr = true;
                }
                Some(value) if value.starts_with('-') => {
                    return Err(format!("unknown catalog option {value:?}"));
                }
                _ if project_root.is_some() => {
                    return Err("catalog accepts exactly one project root".to_owned());
                }
                _ => project_root = Some(PathBuf::from(argument)),
            }
            index += 1;
        }
        if format != OutputFormat::Json {
            return Err("catalog requires --format json".to_owned());
        }
        Ok(Self::Catalog(CatalogOptions {
            cache,
            project_root: project_root
                .ok_or_else(|| "catalog requires a project root".to_owned())?,
            format,
            concurrency,
            trace_stderr,
        }))
    }
}

fn parse_concurrency(value: &std::ffi::OsStr) -> Result<usize, String> {
    value
        .to_str()
        .ok_or_else(|| "concurrency is not valid UTF-8".to_owned())?
        .parse::<usize>()
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| "--concurrency requires a positive integer".to_owned())
}

fn parse_input_limit(value: Option<&str>) -> Result<usize, String> {
    value
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| (1..=isize::MAX as usize).contains(value))
        .ok_or_else(|| {
            format!(
                "--max-input-bytes requires an integer from 1 to {}",
                isize::MAX
            )
        })
}

fn reject_trailing_arguments(mut arguments: impl Iterator<Item = OsString>) -> Result<(), String> {
    if arguments.next().is_some() {
        Err("unexpected trailing arguments".to_owned())
    } else {
        Ok(())
    }
}

fn parse_format(value: &std::ffi::OsStr) -> Result<OutputFormat, String> {
    match value.to_str() {
        Some("text") => Ok(OutputFormat::Text),
        Some("json") => Ok(OutputFormat::Json),
        Some(value) => Err(format!("unsupported output format {value:?}")),
        None => Err("output format is not valid UTF-8".to_owned()),
    }
}
fn decode_package_exports(
    source: &[u8],
    package: &Package,
    only_datatables: bool,
) -> (Vec<DecodedAsset>, Vec<DecodeErrorOutput>) {
    let schemas = EmptySchemas;
    let context = AssetDecodeContext {
        source,
        package,
        schemas: &schemas,
    };
    let mut assets = Vec::new();
    let mut decode_errors = Vec::new();
    for export in &package.exports {
        if only_datatables {
            let is_table = export.class_path.as_ref().is_some_and(|class| {
                matches!(class.as_str(), DATATABLE_CLASS | COMPOSITE_DATATABLE_CLASS)
            });
            if !is_table {
                continue;
            }
        }
        match decode_export(export, &context) {
            Ok(Some(decoded)) => assets.push(decoded),
            Ok(None) => {}
            Err(error) => {
                decode_errors.push(DecodeErrorOutput {
                    object_path: export.object_path.to_string(),
                    class_path: export.class_path.as_ref().map(ToString::to_string),
                    kind: asset_error_kind_name(error.kind()),
                    message: error.message().to_owned(),
                });
            }
        }
    }
    (assets, decode_errors)
}

fn package_output_from_package(package: &Package) -> PackageOutput {
    let summary = &package.summary;
    PackageOutput {
        name: summary.package_name.clone(),
        version: VersionOutput {
            legacy_file: summary.versions.legacy_file_version,
            legacy_ue3: summary.versions.legacy_ue3,
            ue4: summary.versions.ue4,
            ue5: summary.versions.ue5,
            licensee: summary.versions.licensee,
        },
        package_flags: summary.versions.package_flags.bits(),
        summary_size: summary.span.len(),
        total_header_size: summary.total_header_size,
        names: TableOutput::from(summary.names),
        soft_object_paths: summary
            .soft_object_paths
            .map(|table| SoftObjectPathsOutput {
                count: table.count,
                offset: table.offset.get(),
                parsed_count: package.soft_object_paths.len(),
            }),
        imports: TableOutput::from(summary.imports),
        exports: TableOutput::from(summary.exports),
    }
}

fn inspect(options: &InspectOptions) -> u8 {
    let trace = options.trace_stderr || streaming::trace_enabled();
    let input_name = options.input.display_name();
    let t_read = Instant::now();
    let bytes = match read_input(&options.input, options.max_input_bytes) {
        Ok(bytes) => bytes,
        Err(error) => return write_input_error(options.format, input_name, error, true),
    };
    let read_ms = t_read.elapsed().as_secs_f64() * 1000.0;

    let t_parse = Instant::now();
    let package = match Package::parse(&bytes) {
        Ok(package) => package,
        Err(error) => {
            let exit_code = exit_code_for_package_error(&error);
            write_error(
                options.format,
                ErrorOutput::package(input_name, &error).for_inspection(),
            );
            return exit_code;
        }
    };
    let parse_header_ms = t_parse.elapsed().as_secs_f64() * 1000.0;

    let t_decode = Instant::now();
    let (assets, decode_errors) = decode_package_exports(&bytes, &package, false);
    let decode_exports_ms = t_decode.elapsed().as_secs_f64() * 1000.0;
    let partial = !decode_errors.is_empty();
    let row_count: usize = assets
        .iter()
        .map(|asset| match asset {
            DecodedAsset::DataTable(table) => table.rows.len(),
            DecodedAsset::CurveTable(curve) => curve.rows.len(),
            _ => 0,
        })
        .sum();

    let t_serialize = Instant::now();
    let (exit, output_bytes) = match options.format {
        OutputFormat::Json => {
            let direct = streaming::DirectInspectOutput {
                path: &input_name,
                package: &package,
                package_output: package_output_from_package(&package),
                assets: &assets,
                decode_errors: &decode_errors,
            };
            match streaming::write_json_line_stdout(&direct) {
                Ok(written) => (EXIT_SUCCESS, written),
                Err(error) => {
                    eprintln!("uasset: {error}");
                    (EXIT_INTERNAL, 0)
                }
            }
        }
        OutputFormat::Text => {
            let mut output = InspectOutput::from_summary(input_name, &package.summary);
            if let Some(table) = &mut output.package.soft_object_paths {
                table.parsed_count = package.soft_object_paths.len();
            }
            output.assets = assets
                .into_iter()
                .map(|decoded| asset_output_from_decoded(&package, decoded))
                .collect();
            output.decode_errors = decode_errors;
            if partial {
                output.status = "partial";
            }
            let rendered = render_text_output(&output).into_bytes();
            let written = rendered.len();
            (write_stdout(&rendered), written)
        }
    };
    let serialize_ms = t_serialize.elapsed().as_secs_f64() * 1000.0;
    if trace {
        streaming::emit_trace(&streaming::UassetTraceOutput {
            event: "uasset_trace",
            operation: "inspect",
            read_ms,
            parse_header_ms,
            decode_exports_ms,
            serialize_ms,
            input_bytes: bytes.len(),
            output_bytes,
            export_count: package.exports.len(),
            row_count,
        });
    }
    if exit == EXIT_SUCCESS && partial {
        EXIT_PARTIAL
    } else {
        exit
    }
}

fn authoring(options: &InspectOptions) -> u8 {
    if options.format != OutputFormat::Json {
        eprintln!("uasset: authoring requires --format json");
        return EXIT_USAGE;
    }

    let trace = options.trace_stderr || streaming::trace_enabled();
    let input_name = options.input.display_name();
    let t_read = Instant::now();
    let bytes = match read_input(&options.input, options.max_input_bytes) {
        Ok(bytes) => bytes,
        Err(error) => return write_input_error(options.format, input_name, error, false),
    };
    let read_ms = t_read.elapsed().as_secs_f64() * 1000.0;

    let t_parse = Instant::now();
    let package = match Package::parse(&bytes) {
        Ok(package) => package,
        Err(error) => {
            let exit_code = exit_code_for_package_error(&error);
            write_error(options.format, ErrorOutput::package(input_name, &error));
            return exit_code;
        }
    };
    let parse_header_ms = t_parse.elapsed().as_secs_f64() * 1000.0;

    let t_decode = Instant::now();
    let (assets, decode_errors) = decode_package_exports(&bytes, &package, true);
    let decode_exports_ms = t_decode.elapsed().as_secs_f64() * 1000.0;

    let mut tables = assets.iter().filter_map(|asset| match asset {
        DecodedAsset::DataTable(table) => Some(table),
        _ => None,
    });
    let Some(table) = tables.next() else {
        eprintln!("uasset: package contains no supported DataTable export");
        return EXIT_UNSUPPORTED;
    };
    if tables.next().is_some() {
        eprintln!("uasset: package contains more than one DataTable export");
        return EXIT_UNSUPPORTED;
    }

    let t_serialize = Instant::now();
    let partial = !decode_errors.is_empty() || streaming::table_contains_unsupported(table);
    let snapshot = streaming::DirectAuthoringSnapshot {
        package: &package,
        table,
        decode_errors: &decode_errors,
        partial,
    };
    let (exit, output_bytes) = match streaming::write_json_line_stdout(&snapshot) {
        Ok(written) => (EXIT_SUCCESS, written),
        Err(error) => {
            eprintln!("uasset: {error}");
            (EXIT_INTERNAL, 0)
        }
    };
    let serialize_ms = t_serialize.elapsed().as_secs_f64() * 1000.0;
    if trace {
        streaming::emit_trace(&streaming::UassetTraceOutput {
            event: "uasset_trace",
            operation: "authoring",
            read_ms,
            parse_header_ms,
            decode_exports_ms,
            serialize_ms,
            input_bytes: bytes.len(),
            output_bytes,
            export_count: package.exports.len(),
            row_count: table.rows.len(),
        });
    }
    if exit == EXIT_SUCCESS && partial {
        EXIT_PARTIAL
    } else {
        exit
    }
}

fn catalog(options: &CatalogOptions) -> u8 {
    let trace = options.trace_stderr || streaming::trace_enabled();
    let content_root = options.project_root.join("Content");
    let mut asset_paths = Vec::new();
    let t_enumerate = Instant::now();
    emit_catalog_progress(CatalogProgressOutput {
        event: "catalog_progress",
        cache_hits: 0,
        phase: "enumerating",
        processed_assets: 0,
        tables_found: 0,
        total_assets: 0,
    });
    if let Err(error) = discover_uassets(&content_root, &mut asset_paths) {
        write_error(
            options.format,
            ErrorOutput::io(
                content_root.to_string_lossy().into_owned(),
                error.to_string(),
            ),
        );
        return EXIT_IO;
    }
    asset_paths.sort();
    let enumerate_ms = t_enumerate.elapsed().as_secs_f64() * 1000.0;
    let total_assets = asset_paths.len();
    let t_scan = Instant::now();
    let cache_limit = ArchiveLimits::default().max_allocation_bytes;
    let mut cached_by_path = load_catalog_cache(options.cache.as_deref(), cache_limit)
        .map(|cache| {
            cache
                .entries
                .into_iter()
                .map(|entry| (entry.path.clone(), entry))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    let mut completed_entries = Vec::new();
    let mut pending = Vec::new();
    for asset_path in asset_paths {
        match asset_signature(asset_path) {
            Ok(signature) => {
                let path = signature.path.to_string_lossy().into_owned();
                match cached_by_path.remove(&path) {
                    Some(entry) if cache_entry_matches(&entry, &signature) => {
                        completed_entries.push(entry);
                    }
                    _ => pending.push(signature),
                }
            }
            Err(entry) => completed_entries.push(entry),
        }
    }
    let cache_hits = completed_entries
        .iter()
        .filter(|entry| entry.failure_code.as_deref() != Some("asset_io"))
        .count();
    let cached_tables = completed_entries
        .iter()
        .map(|entry| entry.tables.len())
        .sum();
    emit_catalog_progress(CatalogProgressOutput {
        event: "catalog_progress",
        cache_hits,
        phase: "scanning",
        processed_assets: completed_entries.len(),
        tables_found: cached_tables,
        total_assets,
    });

    let processed = AtomicUsize::new(completed_entries.len());
    let table_count = AtomicUsize::new(cached_tables);
    let next_index = AtomicUsize::new(0);
    let worker_count = options.concurrency.min(pending.len().max(1));
    let pending_slice = pending.as_slice();
    let results = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let processed = &processed;
            let table_count = &table_count;
            let next_index = &next_index;
            handles.push(scope.spawn(move || {
                let mut entries = Vec::new();
                loop {
                    let index = next_index.fetch_add(1, Ordering::Relaxed);
                    let Some(signature) = pending_slice.get(index) else {
                        break;
                    };
                    let entry = inspect_asset_for_catalog(signature);
                    let tables_found = table_count.fetch_add(entry.tables.len(), Ordering::Relaxed)
                        + entry.tables.len();
                    let processed_assets = processed.fetch_add(1, Ordering::Relaxed) + 1;
                    if processed_assets % PROGRESS_INTERVAL == 0 || processed_assets == total_assets
                    {
                        emit_catalog_progress(CatalogProgressOutput {
                            event: "catalog_progress",
                            cache_hits,
                            phase: "scanning",
                            processed_assets,
                            tables_found,
                            total_assets,
                        });
                    }
                    entries.push(entry);
                }
                entries
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join().expect("catalog worker must not panic"))
            .collect::<Vec<_>>()
    });

    for result in results {
        completed_entries.extend(result);
    }
    completed_entries.sort_by(|left, right| left.path.cmp(&right.path));
    let scan_ms = t_scan.elapsed().as_secs_f64() * 1000.0;
    let t_write_cache = Instant::now();
    emit_catalog_progress(CatalogProgressOutput {
        event: "catalog_progress",
        cache_hits,
        phase: "writing_cache",
        processed_assets: total_assets,
        tables_found: table_count.load(Ordering::Relaxed),
        total_assets,
    });

    let mut failure_counts = BTreeMap::<String, usize>::new();
    let mut tables = Vec::new();
    for entry in &completed_entries {
        tables.extend(entry.tables.clone());
        if let Some(code) = &entry.failure_code {
            *failure_counts.entry(code.clone()).or_insert(0) += 1;
        }
    }
    if save_catalog_cache(options.cache.as_deref(), &completed_entries).is_err() {
        *failure_counts
            .entry("catalog_cache_write".to_owned())
            .or_insert(0) += 1;
    }
    let write_cache_ms = t_write_cache.elapsed().as_secs_f64() * 1000.0;
    tables.sort_by(|left, right| left.object_path.cmp(&right.object_path));
    let diagnostics = failure_counts
        .into_iter()
        .map(|(code, count)| CatalogDiagnosticOutput {
            message: format!("{count} saved asset(s) could not be cataloged ({code})"),
            path: options.project_root.to_string_lossy().into_owned(),
            retry_safe: matches!(code.as_str(), "asset_io" | "catalog_cache_write"),
            code,
        })
        .collect();
    let output = CatalogOutput {
        schema_version: CATALOG_SCHEMA_VERSION,
        cache_hits,
        changed_assets: pending.len(),
        project_root: options.project_root.to_string_lossy().into_owned(),
        scanned_assets: total_assets,
        tables,
        diagnostics,
    };
    let t_serialize = Instant::now();
    let (exit, output_bytes) = match streaming::write_json_line_stdout(&output) {
        Ok(written) => (EXIT_SUCCESS, written),
        Err(error) => {
            eprintln!("uasset: {error}");
            (EXIT_INTERNAL, 0)
        }
    };
    let serialize_ms = t_serialize.elapsed().as_secs_f64() * 1000.0;
    if trace {
        streaming::emit_catalog_trace(&streaming::UassetCatalogTraceOutput {
            event: "uasset_catalog_trace",
            operation: "catalog",
            enumerate_ms,
            scan_ms,
            write_cache_ms,
            serialize_ms,
            scanned_assets: total_assets,
            cache_hits,
            tables_found: output.tables.len(),
            output_bytes,
        });
    }
    if exit == EXIT_SUCCESS {
        emit_catalog_progress(CatalogProgressOutput {
            event: "catalog_progress",
            cache_hits,
            phase: "ready",
            processed_assets: total_assets,
            tables_found: output.tables.len(),
            total_assets,
        });
    }
    exit
}

fn discover_uassets(directory: &Path, found: &mut Vec<PathBuf>) -> io::Result<()> {
    let mut entries = fs::read_dir(directory)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            discover_uassets(&entry.path(), found)?;
        } else if file_type.is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "uasset")
        {
            found.push(entry.path());
        }
    }
    Ok(())
}

#[derive(Clone)]
struct AssetSignature {
    modified_nanos: u64,
    path: PathBuf,
    size: u64,
}

fn asset_signature(path: PathBuf) -> Result<AssetSignature, CatalogCacheEntry> {
    let metadata =
        fs::metadata(&path).map_err(|_| CatalogCacheEntry::failure(&path, "asset_io"))?;
    let modified_nanos = metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| {
            u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
        });
    Ok(AssetSignature {
        modified_nanos,
        path,
        size: metadata.len(),
    })
}

fn cache_entry_matches(entry: &CatalogCacheEntry, signature: &AssetSignature) -> bool {
    entry.path == signature.path.to_string_lossy()
        && entry.size == signature.size
        && entry.modified_nanos == signature.modified_nanos
}

fn inspect_asset_for_catalog(signature: &AssetSignature) -> CatalogCacheEntry {
    let package = match read_package_header(signature) {
        Ok(package) => package,
        Err(code) => {
            return CatalogCacheEntry {
                failure_code: Some(code.to_owned()),
                modified_nanos: signature.modified_nanos,
                path: signature.path.to_string_lossy().into_owned(),
                size: signature.size,
                tables: Vec::new(),
            };
        }
    };
    let mut tables = Vec::new();
    for export in &package.exports {
        let Some(class_path) = export.class_path.as_ref().map(ToString::to_string) else {
            continue;
        };
        if !matches!(
            class_path.as_str(),
            DATATABLE_CLASS | COMPOSITE_DATATABLE_CLASS
        ) {
            continue;
        }
        tables.push(CatalogTableOutput {
            asset_path: signature.path.to_string_lossy().into_owned(),
            authority: CatalogAuthorityOutput {
                kind: "project_files".to_owned(),
                package_name: package.summary.package_name.clone(),
            },
            completeness: "partial".to_owned(),
            kind: if class_path == DATATABLE_CLASS {
                "data_table".to_owned()
            } else {
                "composite_data_table".to_owned()
            },
            object_path: export.object_path.to_string(),
            parent_tables: Vec::new(),
            row_struct: String::new(),
            schema: CatalogSchemaOutput {
                reason:
                    "Catalog metadata is header-only; open the table to decode its saved schema."
                        .to_owned(),
                status: "unavailable".to_owned(),
            },
        });
    }
    CatalogCacheEntry {
        failure_code: None,
        modified_nanos: signature.modified_nanos,
        path: signature.path.to_string_lossy().into_owned(),
        size: signature.size,
        tables,
    }
}

fn read_package_header(signature: &AssetSignature) -> Result<Package, &'static str> {
    let file_len = usize::try_from(signature.size).map_err(|_| "asset_resource_limit")?;
    if file_len == 0 {
        return Err("asset_malformed_data");
    }
    let mut file = File::open(&signature.path).map_err(|_| "asset_io")?;
    let mut prefix_len = HEADER_PROBE_BYTES.min(file_len);
    let mut bytes = vec![0; prefix_len];
    file.read_exact(&mut bytes).map_err(|_| "asset_io")?;
    let summary = loop {
        match PackageSummary::parse_with_file_len(&bytes, file_len) {
            Ok(summary) => break summary,
            Err(error)
                if error.kind() == PackageErrorKind::MalformedData
                    && prefix_len < MAX_SUMMARY_BYTES.min(file_len) =>
            {
                let next_len = (prefix_len * 2).min(MAX_SUMMARY_BYTES).min(file_len);
                bytes.resize(next_len, 0);
                file.read_exact(&mut bytes[prefix_len..])
                    .map_err(|_| "asset_io")?;
                prefix_len = next_len;
            }
            Err(error) => return Err(package_error_code(&error)),
        }
    };
    let header_len =
        usize::try_from(summary.total_header_size).map_err(|_| "asset_resource_limit")?;
    if header_len > MAX_HEADER_BYTES {
        return Err("asset_resource_limit");
    }
    if header_len > bytes.len() {
        let previous_len = bytes.len();
        bytes.resize(header_len, 0);
        file.read_exact(&mut bytes[previous_len..])
            .map_err(|_| "asset_io")?;
    } else {
        bytes.truncate(header_len);
    }
    Package::parse_header(&bytes, file_len).map_err(|error| package_error_code(&error))
}

fn package_error_code(error: &PackageError) -> &'static str {
    match error.kind() {
        PackageErrorKind::MalformedData => "asset_malformed_data",
        PackageErrorKind::ResourceLimit => "asset_resource_limit",
        PackageErrorKind::UnsupportedFormat => "asset_unsupported_format",
        PackageErrorKind::UnsupportedVersion => "asset_unsupported_version",
        PackageErrorKind::UnsupportedCapability => "asset_unsupported_capability",
    }
}

fn load_catalog_cache(path: Option<&Path>, limit: usize) -> Option<CatalogCache> {
    let bytes = read_bounded_file(path?, limit).ok()?;
    let cache: CatalogCache = serde_json::from_slice(&bytes).ok()?;
    (cache.version == CATALOG_CACHE_VERSION).then_some(cache)
}

fn save_catalog_cache(path: Option<&Path>, entries: &[CatalogCacheEntry]) -> io::Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let rendered = serde_json::to_vec(&CatalogCache {
        entries: entries.to_vec(),
        version: CATALOG_CACHE_VERSION,
    })?;
    fs::write(path, rendered)
}

fn emit_catalog_progress(progress: CatalogProgressOutput) {
    if let Ok(rendered) = serde_json::to_string(&progress) {
        eprintln!("{rendered}");
    }
}

#[derive(Debug)]
enum InputError {
    Io(io::Error),
    LimitExceeded(usize),
    AllocationFailed(usize),
}

impl From<io::Error> for InputError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn read_input(input: &Input, limit: usize) -> Result<Vec<u8>, InputError> {
    match input {
        Input::File(path) => read_bounded_file(path, limit),
        Input::Stdin => read_bounded(io::stdin().lock(), limit),
    }
}

fn read_bounded_file(path: &Path, limit: usize) -> Result<Vec<u8>, InputError> {
    let file = File::open(path)?;
    if file.metadata()?.len() > limit as u64 {
        return Err(InputError::LimitExceeded(limit));
    }
    read_bounded(file, limit)
}

fn read_bounded(reader: impl Read, limit: usize) -> Result<Vec<u8>, InputError> {
    // The extra byte distinguishes an exact fit from an oversized input.
    let mut reader = reader.take(limit as u64 + 1);
    let mut bytes = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        let count = match reader.read(&mut chunk) {
            Ok(0) => return Ok(bytes),
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        let len = bytes.len() + count;
        if len > limit {
            return Err(InputError::LimitExceeded(limit));
        }
        if len > bytes.capacity() {
            // Grow geometrically while keeping the buffer capacity within the input limit.
            let capacity = len.max(bytes.capacity().saturating_mul(2).min(limit));
            bytes
                .try_reserve_exact(capacity - bytes.len())
                .map_err(|_| InputError::AllocationFailed(capacity))?;
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
}

fn write_input_error(
    format: OutputFormat,
    path: String,
    error: InputError,
    inspection: bool,
) -> u8 {
    let (exit_code, output) = match error {
        InputError::Io(error) => (EXIT_IO, ErrorOutput::io(path, error.to_string())),
        InputError::LimitExceeded(limit) => (
            EXIT_RESOURCE_LIMIT,
            ErrorOutput::new(
                path,
                "resource_limit",
                format!("input exceeds the {limit}-byte limit"),
            ),
        ),
        InputError::AllocationFailed(capacity) => (
            EXIT_RESOURCE_LIMIT,
            ErrorOutput::new(
                path,
                "resource_limit",
                format!("could not allocate {capacity} bytes for input"),
            ),
        ),
    };
    if inspection {
        write_error(format, output.for_inspection());
    } else {
        write_error(format, output);
    }
    exit_code
}

fn render_text_output(output: &InspectOutput) -> String {
    let mut rendered = String::new();
    writeln!(rendered, "path: {}", output.path).unwrap();
    writeln!(rendered, "package_name: {}", output.package.name).unwrap();
    writeln!(
        rendered,
        "version: legacy={} ue4={} ue5={} licensee={}",
        output.package.version.legacy_file,
        output.package.version.ue4,
        output.package.version.ue5,
        output.package.version.licensee
    )
    .unwrap();
    writeln!(rendered, "package_flags: {}", output.package.package_flags).unwrap();
    writeln!(rendered, "summary_size: {}", output.package.summary_size).unwrap();
    writeln!(
        rendered,
        "total_header_size: {}",
        output.package.total_header_size
    )
    .unwrap();
    writeln!(
        rendered,
        "names: count={} offset={}",
        output.package.names.count, output.package.names.offset
    )
    .unwrap();
    if let Some(table) = &output.package.soft_object_paths {
        writeln!(
            rendered,
            "soft_object_paths: count={} offset={} parsed={}",
            table.count, table.offset, table.parsed_count
        )
        .unwrap();
    }
    writeln!(
        rendered,
        "imports: count={} offset={}",
        output.package.imports.count, output.package.imports.offset
    )
    .unwrap();
    writeln!(
        rendered,
        "exports: count={} offset={}",
        output.package.exports.count, output.package.exports.offset
    )
    .unwrap();
    for asset in &output.assets {
        asset.render_text(&mut rendered);
    }
    for error in &output.decode_errors {
        writeln!(
            rendered,
            "decode_error: {} [{}] {}",
            error.object_path, error.kind, error.message
        )
        .unwrap();
    }
    rendered
}

impl AssetOutput {
    fn render_text(&self, rendered: &mut String) {
        use AssetOutput::*;

        match self {
            DataTable(table) | CompositeDataTable(table) => {
                let kind = if matches!(self, DataTable(_)) {
                    "DataTable"
                } else {
                    "CompositeDataTable"
                };
                render_asset_header(rendered, kind, &table.object_path, table.row_count, None);
                if let Some(row_struct) = &table.row_struct {
                    writeln!(rendered, "row_struct: {row_struct}").unwrap();
                }
                for row in &table.rows {
                    writeln!(rendered, "  row {}:", row.name).unwrap();
                    render_properties(rendered, &row.properties, "    ");
                }
            }
            CurveTable {
                object_path,
                class_path,
                properties,
                row_count,
                curve_rows,
            } => {
                render_asset_header(
                    rendered,
                    "CurveTable",
                    object_path,
                    *row_count,
                    Some(class_path),
                );
                render_properties(rendered, properties, "  ");
                for row in curve_rows {
                    writeln!(rendered, "  curve {}:", row.name).unwrap();
                    for key in &row.keys {
                        writeln!(rendered, "    {} => {}", key.time, key.value).unwrap();
                    }
                }
            }
            StringTable {
                object_path,
                class_path,
                string_table_namespace,
                string_table_entries,
            } => {
                render_asset_header(rendered, "StringTable", object_path, 0, Some(class_path));
                writeln!(rendered, "namespace: {string_table_namespace}").unwrap();
                for entry in string_table_entries {
                    writeln!(rendered, "  {} = {}", entry.key, entry.source).unwrap();
                }
            }
            DataAsset(object)
            | PrimaryDataAsset(object)
            | UObject { object, .. }
            | Skeleton { object, .. } => {
                let kind = match self {
                    DataAsset(_) => "DataAsset",
                    PrimaryDataAsset(_) => "PrimaryDataAsset",
                    UObject { .. } => "UObject",
                    _ => "Skeleton",
                };
                render_asset_header(
                    rendered,
                    kind,
                    &object.object_path,
                    0,
                    Some(&object.class_path),
                );
                render_properties(rendered, &object.properties, "  ");
                if let Skeleton { bones, .. } = self {
                    if !bones.is_empty() {
                        writeln!(rendered, "  bones: {}", bones.len()).unwrap();
                        for bone in bones {
                            writeln!(rendered, "    {} parent={}", bone.name, bone.parent_index)
                                .unwrap();
                        }
                    }
                }
            }
            Enum {
                object_path,
                class_path,
                enum_cpp_form,
                enum_entries,
            } => {
                render_asset_header(
                    rendered,
                    "Enum",
                    object_path,
                    enum_entries.len(),
                    Some(class_path),
                );
                writeln!(rendered, "cpp_form: {enum_cpp_form}").unwrap();
                for entry in enum_entries {
                    match &entry.display_name {
                        Some(display_name) => writeln!(
                            rendered,
                            "  {} = {} ({display_name:?})",
                            entry.name, entry.value
                        )
                        .unwrap(),
                        None => writeln!(rendered, "  {} = {}", entry.name, entry.value).unwrap(),
                    }
                }
            }
            Struct {
                object_path,
                class_path,
                struct_flags,
                struct_fields,
                properties,
            } => {
                render_asset_header(
                    rendered,
                    "Struct",
                    object_path,
                    struct_fields.len(),
                    Some(class_path),
                );
                writeln!(rendered, "struct_flags: {struct_flags:#x}").unwrap();
                for field in struct_fields {
                    write!(rendered, "  {} ({})", field.name, field.type_name).unwrap();
                    if let Some(path) = &field.referenced_path {
                        write!(rendered, " -> {path}").unwrap();
                    }
                    if let Some(display_name) = &field.display_name {
                        write!(rendered, " [{display_name:?}]").unwrap();
                    }
                    rendered.push('\n');
                }
                render_properties(rendered, properties, "  ");
            }
        }
    }
}

fn render_asset_header(
    rendered: &mut String,
    kind: &str,
    object_path: &str,
    row_count: usize,
    class_path: Option<&str>,
) {
    writeln!(rendered, "asset: {kind} {object_path} rows={row_count}").unwrap();
    if let Some(class_path) = class_path {
        writeln!(rendered, "class: {class_path}").unwrap();
    }
}

fn render_properties(rendered: &mut String, properties: &[PropertyOutput], indent: &str) {
    for property in properties {
        writeln!(
            rendered,
            "{indent}{} ({}) = {}",
            property.name,
            property.type_name,
            property.value.render()
        )
        .unwrap();
    }
}

fn write_stdout(bytes: &[u8]) -> u8 {
    if let Err(error) = io::stdout().lock().write_all(bytes) {
        eprintln!("uasset: failed to write output: {error}");
        EXIT_INTERNAL
    } else {
        EXIT_SUCCESS
    }
}

fn write_error<T: Serialize + std::fmt::Display>(format: OutputFormat, error: ErrorOutput<T>) {
    match format {
        OutputFormat::Text => {
            let location = match (error.offset, error.field.as_deref()) {
                (Some(offset), Some(field)) => format!(" at byte {offset} ({field})"),
                (Some(offset), None) => format!(" at byte {offset}"),
                (None, Some(field)) => format!(" ({field})"),
                (None, None) => String::new(),
            };
            eprintln!(
                "uasset: {} error for {}{location}: {}",
                error.kind, error.path, error.message
            );
        }
        OutputFormat::Json => match serde_json::to_vec(&error) {
            Ok(mut rendered) => {
                rendered.push(b'\n');
                if let Err(write_error) = io::stderr().lock().write_all(&rendered) {
                    eprintln!("uasset: failed to write error output: {write_error}");
                }
            }
            Err(serialization_error) => {
                eprintln!("uasset: failed to serialize error: {serialization_error}");
            }
        },
    }
}

fn exit_code_for_package_error(error: &PackageError) -> u8 {
    match error.kind() {
        PackageErrorKind::MalformedData => EXIT_MALFORMED,
        PackageErrorKind::ResourceLimit => EXIT_RESOURCE_LIMIT,
        PackageErrorKind::UnsupportedFormat
        | PackageErrorKind::UnsupportedVersion
        | PackageErrorKind::UnsupportedCapability => EXIT_UNSUPPORTED,
    }
}

#[derive(Serialize)]
struct CatalogOutput {
    schema_version: u32,
    #[serde(rename = "cacheHits")]
    cache_hits: usize,
    #[serde(rename = "changedAssets")]
    changed_assets: usize,
    #[serde(rename = "projectRoot")]
    project_root: String,
    #[serde(rename = "scannedAssets")]
    scanned_assets: usize,
    tables: Vec<CatalogTableOutput>,
    diagnostics: Vec<CatalogDiagnosticOutput>,
}

#[derive(Clone, Deserialize, Serialize)]
struct CatalogTableOutput {
    #[serde(rename = "assetPath")]
    asset_path: String,
    authority: CatalogAuthorityOutput,
    completeness: String,
    kind: String,
    #[serde(rename = "objectPath")]
    object_path: String,
    #[serde(rename = "parentTables")]
    parent_tables: Vec<String>,
    #[serde(rename = "rowStruct")]
    row_struct: String,
    schema: CatalogSchemaOutput,
}

#[derive(Clone, Deserialize, Serialize)]
struct CatalogAuthorityOutput {
    kind: String,
    #[serde(rename = "packageName")]
    package_name: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct CatalogSchemaOutput {
    reason: String,
    status: String,
}

#[derive(Serialize)]
struct CatalogDiagnosticOutput {
    code: String,
    message: String,
    path: String,
    #[serde(rename = "retrySafe")]
    retry_safe: bool,
}

#[derive(Deserialize, Serialize)]
struct CatalogCache {
    entries: Vec<CatalogCacheEntry>,
    version: u32,
}

#[derive(Clone, Deserialize, Serialize)]
struct CatalogCacheEntry {
    failure_code: Option<String>,
    modified_nanos: u64,
    path: String,
    size: u64,
    tables: Vec<CatalogTableOutput>,
}

impl CatalogCacheEntry {
    fn failure(path: &Path, code: &str) -> Self {
        Self {
            failure_code: Some(code.to_owned()),
            modified_nanos: 0,
            path: path.to_string_lossy().into_owned(),
            size: 0,
            tables: Vec::new(),
        }
    }
}

#[derive(Serialize)]
struct CatalogProgressOutput {
    event: &'static str,
    #[serde(rename = "cacheHits")]
    cache_hits: usize,
    phase: &'static str,
    #[serde(rename = "processedAssets")]
    processed_assets: usize,
    #[serde(rename = "tablesFound")]
    tables_found: usize,
    #[serde(rename = "totalAssets")]
    total_assets: usize,
}

#[derive(Serialize)]
struct InspectOutput {
    schema_version: u32,
    status: &'static str,
    path: String,
    package: PackageOutput,
    assets: Vec<AssetOutput>,
    /// Exports that failed to decode. Non-empty implies `status: "partial"`.
    decode_errors: Vec<DecodeErrorOutput>,
}

#[derive(Serialize)]
struct DecodeErrorOutput {
    object_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    class_path: Option<String>,
    kind: &'static str,
    message: String,
}

impl InspectOutput {
    fn from_summary(path: String, summary: &PackageSummary) -> Self {
        Self {
            schema_version: INSPECTION_SCHEMA_VERSION,
            status: "ok",
            path,
            package: PackageOutput {
                name: summary.package_name.clone(),
                version: VersionOutput {
                    legacy_file: summary.versions.legacy_file_version,
                    legacy_ue3: summary.versions.legacy_ue3,
                    ue4: summary.versions.ue4,
                    ue5: summary.versions.ue5,
                    licensee: summary.versions.licensee,
                },
                package_flags: summary.versions.package_flags.bits(),
                summary_size: summary.span.len(),
                total_header_size: summary.total_header_size,
                names: TableOutput::from(summary.names),
                soft_object_paths: summary
                    .soft_object_paths
                    .map(|table| SoftObjectPathsOutput {
                        count: table.count,
                        offset: table.offset.get(),
                        parsed_count: 0,
                    }),
                imports: TableOutput::from(summary.imports),
                exports: TableOutput::from(summary.exports),
            },
            assets: Vec::new(),
            decode_errors: Vec::new(),
        }
    }

    /// Decodes every export, collecting per-export failures instead of aborting.
    /// A single unsupported or malformed export no longer blanks the whole file;
    /// callers report `status: "partial"` when `decode_errors` is non-empty.
    #[cfg(test)]
    fn from_package(path: String, source: &[u8], package: &Package) -> Self {
        let mut output = Self::from_summary(path, &package.summary);
        if let Some(table) = &mut output.package.soft_object_paths {
            table.parsed_count = package.soft_object_paths.len();
        }
        let schemas = EmptySchemas;
        let context = AssetDecodeContext {
            source,
            package,
            schemas: &schemas,
        };
        for export in &package.exports {
            match decode_export(export, &context) {
                Ok(Some(decoded)) => {
                    output
                        .assets
                        .push(asset_output_from_decoded(package, decoded));
                }
                Ok(None) => {}
                Err(error) => {
                    output.decode_errors.push(DecodeErrorOutput {
                        object_path: export.object_path.to_string(),
                        class_path: export.class_path.as_ref().map(ToString::to_string),
                        kind: asset_error_kind_name(error.kind()),
                        message: error.message().to_owned(),
                    });
                }
            }
        }
        if !output.decode_errors.is_empty() {
            output.status = "partial";
        }
        output
    }
}

fn asset_error_kind_name(kind: AssetErrorKind) -> &'static str {
    match kind {
        AssetErrorKind::MalformedData => "malformed_data",
        AssetErrorKind::ResourceLimit => "resource_limit",
        AssetErrorKind::UnsupportedFormat => "unsupported_format",
        AssetErrorKind::UnsupportedVersion => "unsupported_version",
        AssetErrorKind::UnsupportedCapability => "unsupported_capability",
    }
}

fn asset_output_from_decoded(package: &Package, decoded: DecodedAsset) -> AssetOutput {
    match decoded {
        DecodedAsset::DataTable(datatable) => {
            let table = DataTableOutput {
                object_path: datatable.object_path.to_string(),
                row_struct: datatable.row_struct.map(|path| path.to_string()),
                parent_tables: datatable
                    .parent_tables
                    .iter()
                    .map(|path| path.to_string())
                    .collect(),
                row_count: datatable.rows.len(),
                rows: datatable
                    .rows
                    .iter()
                    .map(|row| RowOutput {
                        name: resolve_name_or_placeholder(package, row.name),
                        properties: property_outputs(package, &row.properties),
                    })
                    .collect(),
            };
            match datatable.kind {
                uasset_parser::asset::DataTableKind::Plain => AssetOutput::DataTable(table),
                uasset_parser::asset::DataTableKind::Composite => {
                    AssetOutput::CompositeDataTable(table)
                }
            }
        }
        DecodedAsset::CurveTable(curve_table) => AssetOutput::CurveTable {
            object_path: curve_table.object_path.to_string(),
            class_path: uasset_parser::asset::CURVETABLE_CLASS.to_owned(),
            properties: property_outputs(package, &curve_table.properties),
            row_count: curve_table.rows.len(),
            curve_rows: curve_table
                .rows
                .iter()
                .map(|row| CurveRowOutput {
                    name: resolve_name_or_placeholder(package, row.name),
                    keys: row
                        .keys
                        .iter()
                        .map(|key| CurveKeyOutput {
                            time: key.time(),
                            value: key.value(),
                        })
                        .collect(),
                })
                .collect(),
        },
        DecodedAsset::StringTable(string_table) => AssetOutput::StringTable {
            object_path: string_table.object_path.to_string(),
            class_path: uasset_parser::asset::STRINGTABLE_CLASS.to_owned(),
            string_table_namespace: string_table.namespace,
            string_table_entries: string_table
                .entries
                .into_iter()
                .map(|entry| StringTableEntryOutput {
                    key: entry.key,
                    source: entry.source,
                })
                .collect(),
        },
        DecodedAsset::DataAsset(data_asset) => {
            let object = ObjectPropertiesOutput {
                object_path: data_asset.object_path.to_string(),
                class_path: data_asset.class_path.to_string(),
                object_guid: data_asset.object_guid.map(|guid| guid.to_string()),
                properties: property_outputs(package, &data_asset.properties),
            };
            if data_asset.class_path.as_str() == PRIMARY_DATA_ASSET_CLASS {
                AssetOutput::PrimaryDataAsset(object)
            } else {
                AssetOutput::DataAsset(object)
            }
        }
        DecodedAsset::UObject(object) => AssetOutput::UObject {
            object: ObjectPropertiesOutput {
                object_path: object.object_path.to_string(),
                class_path: object.class_path.to_string(),
                object_guid: object.object_guid.map(|guid| guid.to_string()),
                properties: property_outputs(package, &object.properties),
            },
            tail_bytes: object.tail.len(),
        },
        DecodedAsset::Skeleton(skeleton) => AssetOutput::Skeleton {
            object: ObjectPropertiesOutput {
                object_path: skeleton.object_path.to_string(),
                class_path: SKELETON_CLASS.to_owned(),
                object_guid: skeleton.object_guid.map(|guid| guid.to_string()),
                properties: property_outputs(package, &skeleton.properties),
            },
            bones: skeleton
                .bones
                .iter()
                .map(|bone| BoneOutput {
                    name: resolve_name_or_placeholder(package, bone.name),
                    parent_index: bone.parent_index,
                })
                .collect(),
        },
        DecodedAsset::Enum(decoded_enum) => AssetOutput::Enum {
            object_path: decoded_enum.object_path.to_string(),
            class_path: USERDEFINEDENUM_CLASS.to_owned(),
            enum_cpp_form: enum_cpp_form_name(decoded_enum.cpp_form),
            enum_entries: decoded_enum
                .entries
                .iter()
                .map(|entry| EnumEntryOutput {
                    name: resolve_name_or_placeholder(package, entry.name),
                    value: entry.value,
                    display_name: entry.display_name.clone(),
                })
                .collect(),
        },
        DecodedAsset::Struct(decoded_struct) => AssetOutput::Struct {
            object_path: decoded_struct.object_path.to_string(),
            class_path: USERDEFINEDSTRUCT_CLASS.to_owned(),
            struct_flags: decoded_struct.struct_flags,
            struct_fields: decoded_struct
                .fields
                .iter()
                .map(|field| StructFieldOutput {
                    name: resolve_name_or_placeholder(package, field.name),
                    type_name: resolve_name_or_placeholder(package, field.type_name),
                    referenced_path: field.referenced_path.as_ref().map(ToString::to_string),
                    display_name: field.display_name.clone(),
                })
                .collect(),
            properties: property_outputs(package, &decoded_struct.default_values),
        },
    }
}

fn enum_cpp_form_name(cpp_form: EnumCppForm) -> &'static str {
    match cpp_form {
        EnumCppForm::Regular => "Regular",
        EnumCppForm::Namespaced => "Namespaced",
        EnumCppForm::EnumClass => "EnumClass",
    }
}

fn property_outputs(
    package: &Package,
    stream: &uasset_parser::property::PropertyStream,
) -> Vec<PropertyOutput> {
    stream
        .records
        .iter()
        .map(|record| PropertyOutput::from_record(record, package))
        .collect()
}

struct EmptySchemas;

impl SchemaProvider for EmptySchemas {
    fn find_struct(&self, _path: &uasset_parser::package::ObjectPath) -> Option<&StructSchema> {
        None
    }

    fn find_class(&self, _path: &uasset_parser::package::ObjectPath) -> Option<&ClassSchema> {
        None
    }
}

#[derive(Serialize)]
struct PackageOutput {
    name: String,
    version: VersionOutput,
    package_flags: u32,
    summary_size: u64,
    total_header_size: u32,
    names: TableOutput,
    #[serde(skip_serializing_if = "Option::is_none")]
    soft_object_paths: Option<SoftObjectPathsOutput>,
    imports: TableOutput,
    exports: TableOutput,
}

#[derive(Serialize)]
struct SoftObjectPathsOutput {
    count: u32,
    offset: u64,
    parsed_count: usize,
}

#[derive(Serialize)]
#[serde(tag = "kind")]
enum AssetOutput {
    DataTable(DataTableOutput),
    CompositeDataTable(DataTableOutput),
    CurveTable {
        object_path: String,
        class_path: String,
        properties: Vec<PropertyOutput>,
        row_count: usize,
        curve_rows: Vec<CurveRowOutput>,
    },
    StringTable {
        object_path: String,
        class_path: String,
        string_table_namespace: String,
        string_table_entries: Vec<StringTableEntryOutput>,
    },
    DataAsset(ObjectPropertiesOutput),
    PrimaryDataAsset(ObjectPropertiesOutput),
    UObject {
        #[serde(flatten)]
        object: ObjectPropertiesOutput,
        tail_bytes: u64,
    },
    Skeleton {
        #[serde(flatten)]
        object: ObjectPropertiesOutput,
        bones: Vec<BoneOutput>,
    },
    Enum {
        object_path: String,
        class_path: String,
        enum_cpp_form: &'static str,
        enum_entries: Vec<EnumEntryOutput>,
    },
    Struct {
        object_path: String,
        class_path: String,
        struct_flags: u32,
        struct_fields: Vec<StructFieldOutput>,
        properties: Vec<PropertyOutput>,
    },
}

#[derive(Serialize)]
struct ObjectPropertiesOutput {
    object_path: String,
    class_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    object_guid: Option<String>,
    properties: Vec<PropertyOutput>,
}

#[derive(Serialize)]
struct DataTableOutput {
    object_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    row_struct: Option<String>,
    parent_tables: Vec<String>,
    row_count: usize,
    rows: Vec<RowOutput>,
}

#[derive(Serialize)]
struct BoneOutput {
    name: String,
    parent_index: i32,
}

#[derive(Serialize)]
struct EnumEntryOutput {
    name: String,
    #[serde(serialize_with = "serialize_decimal")]
    value: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

#[derive(Serialize)]
struct StructFieldOutput {
    name: String,
    #[serde(rename = "type")]
    type_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    referenced_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

#[derive(Serialize)]
struct RowOutput {
    name: String,
    properties: Vec<PropertyOutput>,
}

#[derive(Serialize)]
struct CurveRowOutput {
    name: String,
    keys: Vec<CurveKeyOutput>,
}

#[derive(Serialize)]
struct CurveKeyOutput {
    #[serde(serialize_with = "serialize_f32")]
    time: f32,
    #[serde(serialize_with = "serialize_f32")]
    value: f32,
}

#[derive(Serialize)]
struct StringTableEntryOutput {
    key: String,
    source: String,
}

#[derive(Serialize)]
struct PropertyOutput {
    name: String,
    #[serde(rename = "type")]
    type_name: String,
    #[serde(flatten)]
    value: PropertyValueOutput,
}

impl PropertyOutput {
    fn from_record(record: &PropertyRecord, package: &Package) -> Self {
        let value = match &record.value {
            PropertyValue::Raw { reason } => PropertyValueOutput::Raw {
                reason: render_raw_reason(reason),
                size: record.payload.len(),
            },
            value => value_output(package, value),
        };
        Self {
            name: resolve_name_or_placeholder(package, record.name),
            type_name: resolve_name_or_placeholder(package, record.type_name.name),
            value,
        }
    }
}

#[derive(Serialize)]
struct MapEntryOutput {
    key: PropertyValueOutput,
    value: PropertyValueOutput,
}

#[derive(Serialize)]
#[serde(tag = "value_kind", rename_all = "snake_case")]
enum PropertyValueOutput {
    Bool {
        value: bool,
    },
    Int {
        #[serde(serialize_with = "serialize_decimal")]
        value: i64,
    },
    Uint {
        #[serde(serialize_with = "serialize_decimal")]
        value: u64,
    },
    Float {
        #[serde(serialize_with = "serialize_f32")]
        value: f32,
    },
    Double {
        #[serde(serialize_with = "serialize_f64")]
        value: f64,
    },
    Name {
        value: String,
    },
    Enum {
        value: String,
    },
    String {
        value: String,
    },
    Text {
        value: String,
        history: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        namespace: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    Vector {
        #[serde(serialize_with = "serialize_f64")]
        x: f64,
        #[serde(serialize_with = "serialize_f64")]
        y: f64,
        #[serde(serialize_with = "serialize_f64")]
        z: f64,
    },
    IntPoint {
        x: i32,
        y: i32,
    },
    DataTableRowHandle {
        table_object_path: Option<String>,
        row_name: String,
    },
    ObjectRef {
        value: Option<String>,
    },
    Guid {
        value: String,
    },
    SoftObjectPath {
        value: String,
    },
    Array {
        values: Vec<PropertyValueOutput>,
    },
    Set {
        values: Vec<PropertyValueOutput>,
    },
    Map {
        entries: Vec<MapEntryOutput>,
    },
    Struct {
        properties: Vec<PropertyOutput>,
    },
    Raw {
        reason: String,
        size: u64,
    },
}

fn serialize_decimal<T: std::fmt::Display, S: serde::Serializer>(
    value: &T,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_str(value)
}

fn serialize_f32<S: serde::Serializer>(value: &f32, serializer: S) -> Result<S::Ok, S::Error> {
    match special_float(f64::from(*value)) {
        Some(value) => serializer.serialize_str(value),
        None => serializer.serialize_f32(*value),
    }
}

fn serialize_f64<S: serde::Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    match special_float(*value) {
        Some(value) => serializer.serialize_str(value),
        None => serializer.serialize_f64(*value),
    }
}

fn special_float(value: f64) -> Option<&'static str> {
    if value.is_nan() {
        Some("nan")
    } else if value == f64::INFINITY {
        Some("infinity")
    } else if value == f64::NEG_INFINITY {
        Some("-infinity")
    } else {
        None
    }
}

fn value_output(package: &Package, value: &PropertyValue) -> PropertyValueOutput {
    match value {
        PropertyValue::Bool(value) => PropertyValueOutput::Bool { value: *value },
        PropertyValue::Int(value) => PropertyValueOutput::Int { value: *value },
        PropertyValue::UInt(value) => PropertyValueOutput::Uint { value: *value },
        PropertyValue::Float(value) => PropertyValueOutput::Float { value: *value },
        PropertyValue::Double(value) => PropertyValueOutput::Double { value: *value },
        PropertyValue::Name(name) => PropertyValueOutput::Name {
            value: resolve_name_or_placeholder(package, *name),
        },
        PropertyValue::Enum(name) => PropertyValueOutput::Enum {
            value: resolve_name_or_placeholder(package, *name),
        },
        PropertyValue::String(value) => PropertyValueOutput::String {
            value: value.clone(),
        },
        PropertyValue::Text(text) => text_value_output(text),
        PropertyValue::Vector(vector) => PropertyValueOutput::Vector {
            x: vector.x,
            y: vector.y,
            z: vector.z,
        },
        PropertyValue::IntPoint(point) => PropertyValueOutput::IntPoint {
            x: point.x,
            y: point.y,
        },
        PropertyValue::DataTableRowHandle(handle) => PropertyValueOutput::DataTableRowHandle {
            table_object_path: resolve_object_ref(package, handle.table),
            row_name: resolve_name_or_placeholder(package, handle.row_name),
        },
        PropertyValue::ObjectRef(index) => PropertyValueOutput::ObjectRef {
            value: resolve_object_ref(package, *index),
        },
        PropertyValue::Guid(guid) => PropertyValueOutput::Guid {
            value: guid.to_string(),
        },
        PropertyValue::SoftObjectPath(path) => PropertyValueOutput::SoftObjectPath {
            value: path.clone(),
        },
        PropertyValue::Array(values) => PropertyValueOutput::Array {
            values: values
                .iter()
                .map(|value| value_output(package, value))
                .collect(),
        },
        PropertyValue::Set(values) => PropertyValueOutput::Set {
            values: values
                .iter()
                .map(|value| value_output(package, value))
                .collect(),
        },
        PropertyValue::Map(entries) => PropertyValueOutput::Map {
            entries: entries
                .iter()
                .map(|entry| MapEntryOutput {
                    key: value_output(package, &entry.key),
                    value: value_output(package, &entry.value),
                })
                .collect(),
        },
        PropertyValue::Struct(stream) => PropertyValueOutput::Struct {
            properties: stream
                .records
                .iter()
                .map(|record| PropertyOutput::from_record(record, package))
                .collect(),
        },
        PropertyValue::Raw { reason } => PropertyValueOutput::Raw {
            reason: render_raw_reason(reason),
            size: 0,
        },
    }
}

fn text_value_output(text: &uasset_parser::property::TextValue) -> PropertyValueOutput {
    use uasset_parser::property::TextHistory;

    match &text.history {
        TextHistory::None => PropertyValueOutput::Text {
            value: text.source.clone(),
            history: "none",
            namespace: None,
            key: None,
        },
        TextHistory::Base { namespace, key } => PropertyValueOutput::Text {
            value: text.source.clone(),
            history: "base",
            namespace: Some(namespace.clone()),
            key: Some(key.clone()),
        },
    }
}

impl PropertyValueOutput {
    fn render(&self) -> String {
        match self {
            Self::Bool { value } => value.to_string(),
            Self::Int { value } => value.to_string(),
            Self::Uint { value } => value.to_string(),
            Self::Float { value } => value.to_string(),
            Self::Double { value } => value.to_string(),
            Self::Name { value } => value.clone(),
            Self::Enum { value } => value.clone(),
            Self::String { value } => format!("{value:?}"),
            Self::Text { value, .. } => format!("{value:?}"),
            Self::Vector { x, y, z } => format!("({x}, {y}, {z})"),
            Self::IntPoint { x, y } => format!("({x}, {y})"),
            Self::DataTableRowHandle {
                table_object_path,
                row_name,
            } => format!(
                "{} -> {row_name}",
                table_object_path.as_deref().unwrap_or("<none>")
            ),
            Self::ObjectRef { value } => value.clone().unwrap_or_else(|| "null".to_owned()),
            Self::Guid { value } => value.clone(),
            Self::SoftObjectPath { value } => {
                if value.is_empty() {
                    "<none>".to_owned()
                } else {
                    value.clone()
                }
            }
            Self::Array { values } => {
                let rendered: Vec<String> = values.iter().map(Self::render).collect();
                format!("[{}]", rendered.join(", "))
            }
            Self::Set { values } => {
                let rendered: Vec<String> = values.iter().map(Self::render).collect();
                format!("{{{}}}", rendered.join(", "))
            }
            Self::Map { entries } => {
                let rendered: Vec<String> = entries
                    .iter()
                    .map(|entry| format!("{} => {}", entry.key.render(), entry.value.render()))
                    .collect();
                format!("{{{}}}", rendered.join(", "))
            }
            Self::Struct { properties } => {
                let rendered: Vec<String> = properties
                    .iter()
                    .map(|property| format!("{} = {}", property.name, property.value.render()))
                    .collect();
                format!("{{{}}}", rendered.join(", "))
            }
            Self::Raw { reason, size } => format!("<raw {reason}, {size} bytes>"),
        }
    }
}

fn resolve_name_or_placeholder(package: &Package, name: uasset_parser::archive::NameRef) -> String {
    package
        .resolve_name(name)
        .unwrap_or_else(|| "<unresolved>".to_owned())
}

fn resolve_object_ref(package: &Package, index: PackageIndex) -> Option<String> {
    if index == PackageIndex::Null {
        None
    } else {
        package.resolve_index(index).map(|path| path.to_string())
    }
}

fn render_raw_reason(reason: &RawReason) -> String {
    match reason {
        RawReason::UnsupportedType => "unsupported type".to_owned(),
        RawReason::DecoderRejected(detail) => detail.clone(),
    }
}

#[derive(Serialize)]
struct VersionOutput {
    legacy_file: i32,
    legacy_ue3: Option<i32>,
    ue4: i32,
    ue5: i32,
    licensee: i32,
}

#[derive(Serialize)]
struct TableOutput {
    count: u32,
    offset: u64,
}

impl From<TableLocation> for TableOutput {
    fn from(table: TableLocation) -> Self {
        Self {
            count: table.count,
            offset: table.offset.get(),
        }
    }
}

#[derive(Serialize)]
struct ErrorOutput<T = u64> {
    schema_version: u32,
    status: &'static str,
    path: String,
    kind: &'static str,
    message: String,
    field: Option<String>,
    offset: Option<T>,
}

impl ErrorOutput {
    fn for_inspection(self) -> ErrorOutput<String> {
        ErrorOutput {
            schema_version: INSPECTION_SCHEMA_VERSION,
            status: self.status,
            path: self.path,
            kind: self.kind,
            message: self.message,
            field: self.field,
            offset: self.offset.map(|offset| offset.to_string()),
        }
    }

    fn io(path: String, message: String) -> Self {
        Self::new(path, "io", message)
    }

    fn new(path: String, kind: &'static str, message: String) -> Self {
        Self {
            schema_version: LEGACY_ERROR_SCHEMA_VERSION,
            status: "error",
            path,
            kind,
            message,
            field: None,
            offset: None,
        }
    }

    fn package(path: String, error: &PackageError) -> Self {
        let kind = match error.kind() {
            PackageErrorKind::MalformedData => "malformed_data",
            PackageErrorKind::ResourceLimit => "resource_limit",
            PackageErrorKind::UnsupportedFormat => "unsupported_format",
            PackageErrorKind::UnsupportedVersion => "unsupported_version",
            PackageErrorKind::UnsupportedCapability => "unsupported_capability",
        };
        Self {
            schema_version: LEGACY_ERROR_SCHEMA_VERSION,
            status: "error",
            path,
            kind,
            message: error.detail().to_owned(),
            field: Some(error.path().to_owned()),
            offset: error.offset(),
        }
    }
}

const USAGE: &str = "Usage: uasset <inspect|authoring|catalog> <path> [options]\nRun 'uasset help' for command options.";

const HELP: &str = "\
uasset - inspect classic Unreal Engine asset packages

Usage:
  uasset inspect <path|-> [--format text|json] [--max-input-bytes <bytes>]
  uasset authoring <path|-> --format json [--max-input-bytes <bytes>]
  uasset catalog <project-root> [--format json] [--concurrency <count>] [--cache <path>]
  uasset help
  uasset version

Commands:
  inspect    Parse one package and emit decoded assets.
  authoring  Emit the versioned Unreal authoring snapshot for one DataTable package.
  catalog    Discover saved DataTables beneath one Unreal project in a single process.

Input limits:
  inspect and authoring accept files and stdin up to 268435456 bytes (256 MiB) by default.
  Use --max-input-bytes to override that limit. Parser allocation limits are separate.
  Catalog caches larger than 256 MiB or with invalid contents are treated as cache misses.

Output contract:
  stdout     Successful result only.
  stderr     Diagnostics and structured errors only.
  text       Human-readable output (default).
  json       Stable schema-versioned JSON.

Exit codes:
  0          Success
  2          Malformed package data
  3          Unsupported format, version, or capability
  4          Input/output failure
  5          Internal output failure
  6          Partial authoring or inspection result
  7          Input or parser resource limit exceeded
  64         Invalid command-line usage
";

#[cfg(test)]
mod command_tests {
    use super::*;

    #[test]
    fn parses_inspect_contract() {
        assert_eq!(
            Command::parse(vec![
                "inspect".into(),
                "asset.uasset".into(),
                "--format=json".into(),
            ])
            .expect("inspect command"),
            Command::Inspect(InspectOptions {
                input: Input::File(PathBuf::from("asset.uasset")),
                format: OutputFormat::Json,
                max_input_bytes: ArchiveLimits::default().max_allocation_bytes,
                trace_stderr: false,
            })
        );
    }

    #[test]
    fn parses_authoring_contract() {
        assert!(matches!(
            Command::parse(vec![
                "authoring".into(),
                "table.uasset".into(),
                "--format".into(),
                "json".into(),
            ])
            .expect("authoring command"),
            Command::Authoring(_)
        ));
    }

    #[test]
    fn parses_catalog_contract() {
        assert_eq!(
            Command::parse(vec![
                "catalog".into(),
                "project".into(),
                "--concurrency=3".into(),
            ])
            .expect("catalog command"),
            Command::Catalog(CatalogOptions {
                cache: None,
                project_root: PathBuf::from("project"),
                format: OutputFormat::Json,
                concurrency: 3,
                trace_stderr: false,
            })
        );
    }

    #[test]
    fn catalog_cache_requires_matching_path_size_and_timestamp() {
        let signature = AssetSignature {
            modified_nanos: 20,
            path: PathBuf::from("Content/DT_Test.uasset"),
            size: 10,
        };
        let entry = CatalogCacheEntry {
            failure_code: None,
            modified_nanos: 20,
            path: "Content/DT_Test.uasset".to_owned(),
            size: 10,
            tables: Vec::new(),
        };
        assert!(cache_entry_matches(&entry, &signature));
        assert!(!cache_entry_matches(
            &CatalogCacheEntry {
                modified_nanos: 21,
                ..entry.clone()
            },
            &signature
        ));
        assert!(!cache_entry_matches(
            &CatalogCacheEntry { size: 11, ..entry },
            &signature
        ));
    }

    #[test]
    fn parses_stdin_contract() {
        assert_eq!(
            Command::parse(vec!["inspect".into(), "-".into()]).expect("stdin command"),
            Command::Inspect(InspectOptions {
                input: Input::Stdin,
                format: OutputFormat::Text,
                max_input_bytes: ArchiveLimits::default().max_allocation_bytes,
                trace_stderr: false,
            })
        );
    }

    #[test]
    fn parses_input_limit_overrides() {
        let inspect = Command::parse(
            ["inspect", "--max-input-bytes=17", "-"]
                .map(Into::into)
                .to_vec(),
        )
        .unwrap();
        let authoring = Command::parse(
            ["authoring", "-", "--max-input-bytes", "17", "--format=json"]
                .map(Into::into)
                .to_vec(),
        )
        .unwrap();
        assert!(matches!(
            inspect,
            Command::Inspect(InspectOptions {
                max_input_bytes: 17,
                ..
            })
        ));
        assert!(matches!(
            authoring,
            Command::Authoring(InspectOptions {
                max_input_bytes: 17,
                ..
            })
        ));
    }

    #[test]
    fn rejects_invalid_input_limit_overrides() {
        for option in [
            "--max-input-bytes",
            "--max-input-bytes=",
            "--max-input-bytes=0",
            "--max-input-bytes=-1",
            "--max-input-bytes=1KiB",
            "--max-input-bytes=18446744073709551615",
        ] {
            let error =
                Command::parse(vec!["inspect".into(), "-".into(), option.into()]).unwrap_err();
            assert!(
                error.starts_with("--max-input-bytes requires an integer"),
                "{error}"
            );
        }
    }

    #[test]
    fn bounded_read_accepts_an_exact_fit() {
        let input = [42; 9001];
        let bytes = read_bounded(input.as_slice(), input.len()).unwrap();
        assert_eq!(bytes, input);
        assert_eq!(bytes.capacity(), input.len());
    }

    #[test]
    fn bounded_read_consumes_only_one_byte_past_limit() {
        let mut reader = io::Cursor::new([42; 9100]);
        assert!(matches!(
            read_bounded(&mut reader, 9001),
            Err(InputError::LimitExceeded(9001))
        ));
        assert_eq!(reader.position(), 9002);
    }

    #[test]
    fn catalog_cache_accepts_exact_limit_and_ignores_oversized_or_corrupt_data() {
        let unique = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            env::temp_dir().join(format!("uasset-cache-{}-{unique}.json", std::process::id()));
        // Trailing whitespace keeps the oversized input valid JSON.
        let contents = b"{\"entries\":[],\"version\":1} ";
        fs::write(&path, contents).unwrap();
        let exact = load_catalog_cache(Some(&path), contents.len());
        let oversized = load_catalog_cache(Some(&path), contents.len() - 1);
        fs::write(&path, b"{").unwrap();
        let corrupt = load_catalog_cache(Some(&path), contents.len());
        fs::remove_file(path).unwrap();

        assert!(exact.is_some());
        assert!(oversized.is_none());
        assert!(corrupt.is_none());
    }

    #[test]
    fn rejects_multiple_inputs() {
        let error = Command::parse(vec!["inspect".into(), "one".into(), "two".into()]).unwrap_err();
        assert_eq!(error, "inspect accepts exactly one input");
    }
}

#[cfg(test)]
#[path = "uasset/inspection_tests.rs"]
mod inspection_tests;
