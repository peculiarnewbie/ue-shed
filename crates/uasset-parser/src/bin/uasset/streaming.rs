use std::borrow::Cow;
use std::io::{self, BufWriter, Write};

use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
use uasset_parser::Package;
use uasset_parser::archive::NameRef;
use uasset_parser::asset::{
    CURVETABLE_CLASS, DataTableKind, DecodedAsset, DecodedDataTable, DecodedSkeleton,
    DecodedStruct, PRIMARY_DATA_ASSET_CLASS, SKELETON_CLASS, STRINGTABLE_CLASS,
    USERDEFINEDENUM_CLASS, USERDEFINEDSTRUCT_CLASS,
};
use uasset_parser::package::PackageIndex;
use uasset_parser::property::{
    PropertyRecord, PropertyStream, PropertyValue, RawReason, TextHistory,
};

use super::{
    DecodeErrorOutput, INSPECTION_SCHEMA_VERSION, PackageOutput, enum_cpp_form_name, special_float,
};

pub(super) struct CountingWriter<W> {
    inner: W,
    bytes_written: usize,
}

impl<W> CountingWriter<W> {
    pub(super) fn new(inner: W) -> Self {
        Self {
            inner,
            bytes_written: 0,
        }
    }

    pub(super) fn bytes_written(&self) -> usize {
        self.bytes_written
    }
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let count = self.inner.write(buf)?;
        self.bytes_written += count;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub(super) fn write_json_line_stdout<T: Serialize>(value: &T) -> io::Result<usize> {
    let stdout = io::stdout();
    let counting = CountingWriter::new(stdout.lock());
    let mut writer = BufWriter::with_capacity(64 * 1024, counting);
    serde_json::to_writer(&mut writer, value)
        .map_err(|error| io::Error::other(format!("failed to serialize json output: {error}")))?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    let counting = writer.into_inner().map_err(|error| error.into_error())?;
    Ok(counting.bytes_written())
}

#[inline]
fn resolve_name_cow<'a>(package: &'a Package, name: NameRef) -> Cow<'a, str> {
    package
        .resolve_name_cow(name)
        .unwrap_or(Cow::Borrowed("<unresolved>"))
}

#[inline]
fn resolve_object_ref(package: &Package, index: PackageIndex) -> Option<String> {
    if index == PackageIndex::Null {
        None
    } else {
        package.resolve_index(index).map(|path| path.to_string())
    }
}

#[inline]
fn raw_reason_str(reason: &RawReason) -> &str {
    match reason {
        RawReason::UnsupportedType => "unsupported type",
        RawReason::DecoderRejected(detail) => detail.as_str(),
    }
}

struct DecimalStr<T>(T);

impl<T: std::fmt::Display> Serialize for DecimalStr<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

struct JsonF32(f32);

impl Serialize for JsonF32 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match special_float(f64::from(self.0)) {
            Some(token) => serializer.serialize_str(token),
            None => serializer.serialize_f32(self.0),
        }
    }
}

struct JsonF64(f64);

impl Serialize for JsonF64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match special_float(self.0) {
            Some(token) => serializer.serialize_str(token),
            None => serializer.serialize_f64(self.0),
        }
    }
}

struct RowId<'a>(&'a str);

impl Serialize for RowId<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("row:{}", self.0))
    }
}

// ---------------------------------------------------------------------------
// Direct streaming v8 Inspection serializer (zero intermediate DTO clones)
// ---------------------------------------------------------------------------

pub(super) struct DirectInspectOutput<'a> {
    pub(super) path: &'a str,
    pub(super) package: &'a Package,
    pub(super) package_output: PackageOutput,
    pub(super) assets: &'a [DecodedAsset],
    pub(super) decode_errors: &'a [DecodeErrorOutput],
}

impl Serialize for DirectInspectOutput<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let status = if self.decode_errors.is_empty() {
            "ok"
        } else {
            "partial"
        };
        let mut map = serializer.serialize_map(Some(6))?;
        map.serialize_entry("schema_version", &INSPECTION_SCHEMA_VERSION)?;
        map.serialize_entry("status", status)?;
        map.serialize_entry("path", self.path)?;
        map.serialize_entry("package", &self.package_output)?;
        map.serialize_entry(
            "assets",
            &DirectInspectAssets {
                package: self.package,
                assets: self.assets,
            },
        )?;
        map.serialize_entry("decode_errors", self.decode_errors)?;
        map.end()
    }
}

struct DirectInspectAssets<'a> {
    package: &'a Package,
    assets: &'a [DecodedAsset],
}

impl Serialize for DirectInspectAssets<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.assets.len()))?;
        for asset in self.assets {
            seq.serialize_element(&DirectInspectAsset {
                package: self.package,
                asset,
            })?;
        }
        seq.end()
    }
}

struct DirectInspectAsset<'a> {
    package: &'a Package,
    asset: &'a DecodedAsset,
}

impl Serialize for DirectInspectAsset<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.asset {
            DecodedAsset::DataTable(table) => {
                serialize_inspect_datatable(self.package, table, serializer)
            }
            DecodedAsset::CurveTable(curve) => {
                let mut map = serializer.serialize_map(Some(6))?;
                map.serialize_entry("kind", "CurveTable")?;
                map.serialize_entry("object_path", curve.object_path.as_str())?;
                map.serialize_entry("class_path", CURVETABLE_CLASS)?;
                map.serialize_entry(
                    "properties",
                    &DirectInspectProperties {
                        package: self.package,
                        records: &curve.properties.records,
                    },
                )?;
                map.serialize_entry("row_count", &curve.rows.len())?;
                map.serialize_entry(
                    "curve_rows",
                    &DirectInspectCurveRows {
                        package: self.package,
                        rows: &curve.rows,
                    },
                )?;
                map.end()
            }
            DecodedAsset::StringTable(table) => {
                let mut map = serializer.serialize_map(Some(5))?;
                map.serialize_entry("kind", "StringTable")?;
                map.serialize_entry("object_path", table.object_path.as_str())?;
                map.serialize_entry("class_path", STRINGTABLE_CLASS)?;
                map.serialize_entry("string_table_namespace", &table.namespace)?;
                map.serialize_entry(
                    "string_table_entries",
                    &DirectInspectStringTableEntries(&table.entries),
                )?;
                map.end()
            }
            DecodedAsset::DataAsset(asset) => {
                let kind = if asset.class_path.as_str() == PRIMARY_DATA_ASSET_CLASS {
                    "PrimaryDataAsset"
                } else {
                    "DataAsset"
                };
                serialize_inspect_object_properties(
                    self.package,
                    kind,
                    asset.object_path.as_str(),
                    asset.class_path.as_str(),
                    asset.object_guid,
                    &asset.properties,
                    None,
                    None,
                    serializer,
                )
            }
            DecodedAsset::UObject(object) => serialize_inspect_object_properties(
                self.package,
                "UObject",
                object.object_path.as_str(),
                object.class_path.as_str(),
                object.object_guid,
                &object.properties,
                Some(object.tail.len()),
                None,
                serializer,
            ),
            DecodedAsset::Skeleton(skeleton) => {
                serialize_inspect_skeleton(self.package, skeleton, serializer)
            }
            DecodedAsset::Enum(decoded_enum) => {
                let mut map = serializer.serialize_map(Some(5))?;
                map.serialize_entry("kind", "Enum")?;
                map.serialize_entry("object_path", decoded_enum.object_path.as_str())?;
                map.serialize_entry("class_path", USERDEFINEDENUM_CLASS)?;
                map.serialize_entry("enum_cpp_form", enum_cpp_form_name(decoded_enum.cpp_form))?;
                map.serialize_entry(
                    "enum_entries",
                    &DirectInspectEnumEntries {
                        package: self.package,
                        entries: &decoded_enum.entries,
                    },
                )?;
                map.end()
            }
            DecodedAsset::Struct(decoded_struct) => {
                serialize_inspect_struct(self.package, decoded_struct, serializer)
            }
        }
    }
}

fn serialize_inspect_datatable<S: Serializer>(
    package: &Package,
    table: &DecodedDataTable,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let kind = match table.kind {
        DataTableKind::Plain => "DataTable",
        DataTableKind::Composite => "CompositeDataTable",
    };
    let field_count = 5 + usize::from(table.row_struct.is_some());
    let mut map = serializer.serialize_map(Some(field_count))?;
    map.serialize_entry("kind", kind)?;
    map.serialize_entry("object_path", table.object_path.as_str())?;
    if let Some(row_struct) = &table.row_struct {
        map.serialize_entry("row_struct", row_struct.as_str())?;
    }
    map.serialize_entry("parent_tables", &ObjectPathSlice(&table.parent_tables))?;
    map.serialize_entry("row_count", &table.rows.len())?;
    map.serialize_entry(
        "rows",
        &DirectInspectRows {
            package,
            rows: &table.rows,
        },
    )?;
    map.end()
}

#[allow(clippy::too_many_arguments)]
fn serialize_inspect_object_properties<S: Serializer>(
    package: &Package,
    kind: &'static str,
    object_path: &str,
    class_path: &str,
    object_guid: Option<uasset_parser::archive::Guid>,
    properties: &PropertyStream,
    tail_bytes: Option<u64>,
    bones: Option<&[uasset_parser::asset::SkeletonBone]>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let field_count = 4
        + usize::from(object_guid.is_some())
        + usize::from(tail_bytes.is_some())
        + usize::from(bones.is_some());
    let mut map = serializer.serialize_map(Some(field_count))?;
    map.serialize_entry("kind", kind)?;
    map.serialize_entry("object_path", object_path)?;
    map.serialize_entry("class_path", class_path)?;
    if let Some(guid) = object_guid {
        map.serialize_entry("object_guid", &DecimalStr(guid))?;
    }
    map.serialize_entry(
        "properties",
        &DirectInspectProperties {
            package,
            records: &properties.records,
        },
    )?;
    if let Some(tail) = tail_bytes {
        map.serialize_entry("tail_bytes", &tail)?;
    }
    if let Some(bones) = bones {
        map.serialize_entry("bones", &DirectInspectBones { package, bones })?;
    }
    map.end()
}

fn serialize_inspect_skeleton<S: Serializer>(
    package: &Package,
    skeleton: &DecodedSkeleton,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serialize_inspect_object_properties(
        package,
        "Skeleton",
        skeleton.object_path.as_str(),
        SKELETON_CLASS,
        skeleton.object_guid,
        &skeleton.properties,
        None,
        Some(&skeleton.bones),
        serializer,
    )
}

fn serialize_inspect_struct<S: Serializer>(
    package: &Package,
    decoded_struct: &DecodedStruct,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(Some(6))?;
    map.serialize_entry("kind", "Struct")?;
    map.serialize_entry("object_path", decoded_struct.object_path.as_str())?;
    map.serialize_entry("class_path", USERDEFINEDSTRUCT_CLASS)?;
    map.serialize_entry("struct_flags", &decoded_struct.struct_flags)?;
    map.serialize_entry(
        "struct_fields",
        &DirectInspectStructFields {
            package,
            fields: &decoded_struct.fields,
        },
    )?;
    map.serialize_entry(
        "properties",
        &DirectInspectProperties {
            package,
            records: &decoded_struct.default_values.records,
        },
    )?;
    map.end()
}

struct ObjectPathSlice<'a>(&'a [uasset_parser::package::ObjectPath]);

impl Serialize for ObjectPathSlice<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for path in self.0 {
            seq.serialize_element(path.as_str())?;
        }
        seq.end()
    }
}

struct DirectInspectRows<'a> {
    package: &'a Package,
    rows: &'a [uasset_parser::asset::DataTableRow],
}

impl Serialize for DirectInspectRows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.rows.len()))?;
        for row in self.rows {
            seq.serialize_element(&DirectInspectRow {
                package: self.package,
                row,
            })?;
        }
        seq.end()
    }
}

struct DirectInspectRow<'a> {
    package: &'a Package,
    row: &'a uasset_parser::asset::DataTableRow,
}

impl Serialize for DirectInspectRow<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        let name = resolve_name_cow(self.package, self.row.name);
        map.serialize_entry("name", name.as_ref())?;
        map.serialize_entry(
            "properties",
            &DirectInspectProperties {
                package: self.package,
                records: &self.row.properties.records,
            },
        )?;
        map.end()
    }
}

struct DirectInspectCurveRows<'a> {
    package: &'a Package,
    rows: &'a [uasset_parser::asset::CurveTableRow],
}

impl Serialize for DirectInspectCurveRows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.rows.len()))?;
        for row in self.rows {
            seq.serialize_element(&DirectInspectCurveRow {
                package: self.package,
                row,
            })?;
        }
        seq.end()
    }
}

struct DirectInspectCurveRow<'a> {
    package: &'a Package,
    row: &'a uasset_parser::asset::CurveTableRow,
}

impl Serialize for DirectInspectCurveRow<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        let name = resolve_name_cow(self.package, self.row.name);
        map.serialize_entry("name", name.as_ref())?;
        map.serialize_entry("keys", &DirectInspectCurveKeys(&self.row.keys))?;
        map.end()
    }
}

struct DirectInspectCurveKeys<'a>(&'a [uasset_parser::asset::CurveKey]);

impl Serialize for DirectInspectCurveKeys<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for key in self.0 {
            seq.serialize_element(&DirectInspectCurveKey {
                time: key.time(),
                value: key.value(),
            })?;
        }
        seq.end()
    }
}

struct DirectInspectCurveKey {
    time: f32,
    value: f32,
}

impl Serialize for DirectInspectCurveKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("time", &JsonF32(self.time))?;
        map.serialize_entry("value", &JsonF32(self.value))?;
        map.end()
    }
}

struct DirectInspectStringTableEntries<'a>(&'a [uasset_parser::asset::StringTableEntry]);

impl Serialize for DirectInspectStringTableEntries<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for entry in self.0 {
            seq.serialize_element(&DirectInspectStringTableEntry(entry))?;
        }
        seq.end()
    }
}

struct DirectInspectStringTableEntry<'a>(&'a uasset_parser::asset::StringTableEntry);

impl Serialize for DirectInspectStringTableEntry<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("key", &self.0.key)?;
        map.serialize_entry("source", &self.0.source)?;
        map.end()
    }
}

struct DirectInspectBones<'a> {
    package: &'a Package,
    bones: &'a [uasset_parser::asset::SkeletonBone],
}

impl Serialize for DirectInspectBones<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.bones.len()))?;
        for bone in self.bones {
            seq.serialize_element(&DirectInspectBone {
                package: self.package,
                bone,
            })?;
        }
        seq.end()
    }
}

struct DirectInspectBone<'a> {
    package: &'a Package,
    bone: &'a uasset_parser::asset::SkeletonBone,
}

impl Serialize for DirectInspectBone<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        let name = resolve_name_cow(self.package, self.bone.name);
        map.serialize_entry("name", name.as_ref())?;
        map.serialize_entry("parent_index", &self.bone.parent_index)?;
        map.end()
    }
}

struct DirectInspectEnumEntries<'a> {
    package: &'a Package,
    entries: &'a [uasset_parser::asset::EnumEntry],
}

impl Serialize for DirectInspectEnumEntries<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.entries.len()))?;
        for entry in self.entries {
            seq.serialize_element(&DirectInspectEnumEntry {
                package: self.package,
                entry,
            })?;
        }
        seq.end()
    }
}

struct DirectInspectEnumEntry<'a> {
    package: &'a Package,
    entry: &'a uasset_parser::asset::EnumEntry,
}

impl Serialize for DirectInspectEnumEntry<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let field_count = 2 + usize::from(self.entry.display_name.is_some());
        let mut map = serializer.serialize_map(Some(field_count))?;
        let name = resolve_name_cow(self.package, self.entry.name);
        map.serialize_entry("name", name.as_ref())?;
        map.serialize_entry("value", &DecimalStr(self.entry.value))?;
        if let Some(display_name) = &self.entry.display_name {
            map.serialize_entry("display_name", display_name)?;
        }
        map.end()
    }
}

struct DirectInspectStructFields<'a> {
    package: &'a Package,
    fields: &'a [uasset_parser::asset::StructField],
}

impl Serialize for DirectInspectStructFields<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.fields.len()))?;
        for field in self.fields {
            seq.serialize_element(&DirectInspectStructField {
                package: self.package,
                field,
            })?;
        }
        seq.end()
    }
}

struct DirectInspectStructField<'a> {
    package: &'a Package,
    field: &'a uasset_parser::asset::StructField,
}

impl Serialize for DirectInspectStructField<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let field_count = 2
            + usize::from(self.field.referenced_path.is_some())
            + usize::from(self.field.display_name.is_some());
        let mut map = serializer.serialize_map(Some(field_count))?;
        let name = resolve_name_cow(self.package, self.field.name);
        let type_name = resolve_name_cow(self.package, self.field.type_name);
        map.serialize_entry("name", name.as_ref())?;
        map.serialize_entry("type", type_name.as_ref())?;
        if let Some(referenced) = &self.field.referenced_path {
            map.serialize_entry("referenced_path", referenced.as_str())?;
        }
        if let Some(display_name) = &self.field.display_name {
            map.serialize_entry("display_name", display_name)?;
        }
        map.end()
    }
}

struct DirectInspectProperties<'a> {
    package: &'a Package,
    records: &'a [PropertyRecord],
}

impl Serialize for DirectInspectProperties<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.records.len()))?;
        for record in self.records {
            seq.serialize_element(&DirectInspectProperty {
                package: self.package,
                record,
            })?;
        }
        seq.end()
    }
}

struct DirectInspectProperty<'a> {
    package: &'a Package,
    record: &'a PropertyRecord,
}

impl Serialize for DirectInspectProperty<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        let name = resolve_name_cow(self.package, self.record.name);
        let type_name = resolve_name_cow(self.package, self.record.type_name.name);
        map.serialize_entry("name", name.as_ref())?;
        map.serialize_entry("type", type_name.as_ref())?;
        serialize_inspect_value_fields(
            &mut map,
            self.package,
            &self.record.value,
            self.record.payload.len(),
        )?;
        map.end()
    }
}

struct DirectInspectValue<'a> {
    package: &'a Package,
    value: &'a PropertyValue,
}

impl Serialize for DirectInspectValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        serialize_inspect_value_fields(&mut map, self.package, self.value, 0)?;
        map.end()
    }
}

struct DirectInspectValues<'a> {
    package: &'a Package,
    values: &'a [PropertyValue],
}

impl Serialize for DirectInspectValues<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.values.len()))?;
        for value in self.values {
            seq.serialize_element(&DirectInspectValue {
                package: self.package,
                value,
            })?;
        }
        seq.end()
    }
}

struct DirectInspectMapEntries<'a> {
    package: &'a Package,
    entries: &'a [uasset_parser::property::MapEntry],
}

impl Serialize for DirectInspectMapEntries<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.entries.len()))?;
        for entry in self.entries {
            seq.serialize_element(&DirectInspectMapEntry {
                package: self.package,
                entry,
            })?;
        }
        seq.end()
    }
}

struct DirectInspectMapEntry<'a> {
    package: &'a Package,
    entry: &'a uasset_parser::property::MapEntry,
}

impl Serialize for DirectInspectMapEntry<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry(
            "key",
            &DirectInspectValue {
                package: self.package,
                value: &self.entry.key,
            },
        )?;
        map.serialize_entry(
            "value",
            &DirectInspectValue {
                package: self.package,
                value: &self.entry.value,
            },
        )?;
        map.end()
    }
}

fn serialize_inspect_value_fields<M: SerializeMap>(
    map: &mut M,
    package: &Package,
    value: &PropertyValue,
    raw_size: u64,
) -> Result<(), M::Error> {
    match value {
        PropertyValue::Bool(value) => {
            map.serialize_entry("value_kind", "bool")?;
            map.serialize_entry("value", value)
        }
        PropertyValue::Int(value) => {
            map.serialize_entry("value_kind", "int")?;
            map.serialize_entry("value", &DecimalStr(*value))
        }
        PropertyValue::UInt(value) => {
            map.serialize_entry("value_kind", "uint")?;
            map.serialize_entry("value", &DecimalStr(*value))
        }
        PropertyValue::Float(value) => {
            map.serialize_entry("value_kind", "float")?;
            map.serialize_entry("value", &JsonF32(*value))
        }
        PropertyValue::Double(value) => {
            map.serialize_entry("value_kind", "double")?;
            map.serialize_entry("value", &JsonF64(*value))
        }
        PropertyValue::Name(name) => {
            map.serialize_entry("value_kind", "name")?;
            let resolved = resolve_name_cow(package, *name);
            map.serialize_entry("value", resolved.as_ref())
        }
        PropertyValue::Enum(name) => {
            map.serialize_entry("value_kind", "enum")?;
            let resolved = resolve_name_cow(package, *name);
            map.serialize_entry("value", resolved.as_ref())
        }
        PropertyValue::String(value) => {
            map.serialize_entry("value_kind", "string")?;
            map.serialize_entry("value", value)
        }
        PropertyValue::Text(text) => {
            map.serialize_entry("value_kind", "text")?;
            map.serialize_entry("value", &text.source)?;
            match &text.history {
                TextHistory::None => map.serialize_entry("history", "none"),
                TextHistory::Base { namespace, key } => {
                    map.serialize_entry("history", "base")?;
                    map.serialize_entry("namespace", namespace)?;
                    map.serialize_entry("key", key)
                }
            }
        }
        PropertyValue::Vector(vector) => {
            map.serialize_entry("value_kind", "vector")?;
            map.serialize_entry("x", &JsonF64(vector.x))?;
            map.serialize_entry("y", &JsonF64(vector.y))?;
            map.serialize_entry("z", &JsonF64(vector.z))
        }
        PropertyValue::IntPoint(point) => {
            map.serialize_entry("value_kind", "int_point")?;
            map.serialize_entry("x", &point.x)?;
            map.serialize_entry("y", &point.y)
        }
        PropertyValue::DataTableRowHandle(handle) => {
            map.serialize_entry("value_kind", "data_table_row_handle")?;
            let table = resolve_object_ref(package, handle.table);
            let row = resolve_name_cow(package, handle.row_name);
            map.serialize_entry("table_object_path", &table)?;
            map.serialize_entry("row_name", row.as_ref())
        }
        PropertyValue::ObjectRef(index) => {
            map.serialize_entry("value_kind", "object_ref")?;
            let resolved = resolve_object_ref(package, *index);
            map.serialize_entry("value", &resolved)
        }
        PropertyValue::Guid(guid) => {
            map.serialize_entry("value_kind", "guid")?;
            map.serialize_entry("value", &DecimalStr(*guid))
        }
        PropertyValue::SoftObjectPath(path) => {
            map.serialize_entry("value_kind", "soft_object_path")?;
            map.serialize_entry("value", path)
        }
        PropertyValue::Array(values) => {
            map.serialize_entry("value_kind", "array")?;
            map.serialize_entry("values", &DirectInspectValues { package, values })
        }
        PropertyValue::Set(values) => {
            map.serialize_entry("value_kind", "set")?;
            map.serialize_entry("values", &DirectInspectValues { package, values })
        }
        PropertyValue::Map(entries) => {
            map.serialize_entry("value_kind", "map")?;
            map.serialize_entry("entries", &DirectInspectMapEntries { package, entries })
        }
        PropertyValue::Struct(stream) => {
            map.serialize_entry("value_kind", "struct")?;
            map.serialize_entry(
                "properties",
                &DirectInspectProperties {
                    package,
                    records: &stream.records,
                },
            )
        }
        PropertyValue::Raw { reason } => {
            map.serialize_entry("value_kind", "raw")?;
            map.serialize_entry("reason", raw_reason_str(reason))?;
            map.serialize_entry("size", &raw_size)
        }
    }
}

// ---------------------------------------------------------------------------
// Direct streaming Authoring v2.1 serializer (bypasses InspectOutput entirely)
// ---------------------------------------------------------------------------

pub(super) fn table_contains_unsupported(table: &DecodedDataTable) -> bool {
    table
        .rows
        .iter()
        .any(|row| property_stream_contains_unsupported(&row.properties))
}

fn property_stream_contains_unsupported(stream: &PropertyStream) -> bool {
    stream
        .records
        .iter()
        .any(|record| property_value_contains_unsupported(&record.value))
}

fn property_value_contains_unsupported(value: &PropertyValue) -> bool {
    match value {
        PropertyValue::Raw { .. } => true,
        PropertyValue::Array(values) | PropertyValue::Set(values) => {
            values.iter().any(property_value_contains_unsupported)
        }
        PropertyValue::Map(entries) => entries.iter().any(|entry| {
            property_value_contains_unsupported(&entry.key)
                || property_value_contains_unsupported(&entry.value)
        }),
        PropertyValue::Struct(stream) => property_stream_contains_unsupported(stream),
        _ => false,
    }
}

#[derive(Serialize)]
struct DirectAuthoringContract {
    name: &'static str,
    version: DirectAuthoringVersion,
}

#[derive(Serialize)]
struct DirectAuthoringVersion {
    major: u32,
    minor: u32,
}

#[derive(Serialize)]
struct DirectAuthoringAuthority<'a> {
    kind: &'static str,
    #[serde(rename = "packageName")]
    package_name: &'a str,
}

#[derive(Serialize)]
struct DirectAuthoringProducer {
    name: &'static str,
    version: &'static str,
}

#[derive(Serialize)]
struct DirectAuthoringUnavailable {
    status: &'static str,
    reason: &'static str,
}

pub(super) struct DirectAuthoringSnapshot<'a> {
    pub(super) package: &'a Package,
    pub(super) table: &'a DecodedDataTable,
    pub(super) decode_errors: &'a [DecodeErrorOutput],
    pub(super) partial: bool,
}

impl Serialize for DirectAuthoringSnapshot<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(7))?;
        map.serialize_entry(
            "contract",
            &DirectAuthoringContract {
                name: "unreal-authoring",
                version: DirectAuthoringVersion { major: 2, minor: 1 },
            },
        )?;
        map.serialize_entry(
            "authority",
            &DirectAuthoringAuthority {
                kind: "project_files",
                package_name: &self.package.summary.package_name,
            },
        )?;
        map.serialize_entry(
            "completeness",
            if self.partial { "partial" } else { "complete" },
        )?;
        map.serialize_entry(
            "fingerprint",
            &DirectAuthoringUnavailable {
                status: "unavailable",
                reason: "The saved-package producer does not emit a canonical fingerprint yet.",
            },
        )?;
        map.serialize_entry(
            "producer",
            &DirectAuthoringProducer {
                name: "uasset-parser",
                version: env!("CARGO_PKG_VERSION"),
            },
        )?;
        map.serialize_entry(
            "table",
            &DirectAuthoringTable {
                package: self.package,
                table: self.table,
            },
        )?;
        map.serialize_entry(
            "diagnostics",
            &DirectAuthoringDiagnostics(self.decode_errors),
        )?;
        map.end()
    }
}

struct DirectAuthoringTable<'a> {
    package: &'a Package,
    table: &'a DecodedDataTable,
}

impl Serialize for DirectAuthoringTable<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let kind = match self.table.kind {
            DataTableKind::Plain => "data_table",
            DataTableKind::Composite => "composite_data_table",
        };
        let mut map = serializer.serialize_map(Some(7))?;
        map.serialize_entry("kind", kind)?;
        map.serialize_entry("objectPath", self.table.object_path.as_str())?;
        map.serialize_entry("packageName", &self.package.summary.package_name)?;
        map.serialize_entry(
            "rowStruct",
            self.table
                .row_struct
                .as_ref()
                .map_or("", |path| path.as_str()),
        )?;
        map.serialize_entry("parentTables", &ObjectPathSlice(&self.table.parent_tables))?;
        map.serialize_entry(
            "rows",
            &DirectAuthoringRows {
                package: self.package,
                rows: &self.table.rows,
            },
        )?;
        map.serialize_entry(
            "schema",
            &DirectAuthoringUnavailable {
                status: "unavailable",
                reason: "Saved row-structure schema has not been resolved for this table.",
            },
        )?;
        map.end()
    }
}

struct DirectAuthoringDiagnostics<'a>(&'a [DecodeErrorOutput]);

impl Serialize for DirectAuthoringDiagnostics<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for error in self.0 {
            seq.serialize_element(&DirectAuthoringDiagnostic(error))?;
        }
        seq.end()
    }
}

struct DirectAuthoringDiagnostic<'a>(&'a DecodeErrorOutput);

impl Serialize for DirectAuthoringDiagnostic<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(3))?;
        map.serialize_entry("code", self.0.kind)?;
        map.serialize_entry("message", &self.0.message)?;
        map.serialize_entry("path", &self.0.object_path)?;
        map.end()
    }
}

struct DirectAuthoringRows<'a> {
    package: &'a Package,
    rows: &'a [uasset_parser::asset::DataTableRow],
}

impl Serialize for DirectAuthoringRows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.rows.len()))?;
        for row in self.rows {
            seq.serialize_element(&DirectAuthoringRow {
                package: self.package,
                row,
            })?;
        }
        seq.end()
    }
}

struct DirectAuthoringRow<'a> {
    package: &'a Package,
    row: &'a uasset_parser::asset::DataTableRow,
}

impl Serialize for DirectAuthoringRow<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let name = resolve_name_cow(self.package, self.row.name);
        let mut map = serializer.serialize_map(Some(3))?;
        map.serialize_entry("id", &RowId(name.as_ref()))?;
        map.serialize_entry("name", name.as_ref())?;
        map.serialize_entry(
            "fields",
            &DirectAuthoringFields {
                package: self.package,
                records: &self.row.properties.records,
            },
        )?;
        map.end()
    }
}

struct DirectAuthoringFields<'a> {
    package: &'a Package,
    records: &'a [PropertyRecord],
}

impl Serialize for DirectAuthoringFields<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.records.len()))?;
        for record in self.records {
            seq.serialize_element(&DirectAuthoringField {
                package: self.package,
                record,
            })?;
        }
        seq.end()
    }
}

struct DirectAuthoringField<'a> {
    package: &'a Package,
    record: &'a PropertyRecord,
}

impl Serialize for DirectAuthoringField<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let name = resolve_name_cow(self.package, self.record.name);
        let type_name = resolve_name_cow(self.package, self.record.type_name.name);
        let mut map = serializer.serialize_map(Some(3))?;
        map.serialize_entry("name", name.as_ref())?;
        map.serialize_entry("typeName", type_name.as_ref())?;
        map.serialize_entry(
            "value",
            &DirectAuthoringValue {
                package: self.package,
                value: &self.record.value,
                raw_size: self.record.payload.len(),
            },
        )?;
        map.end()
    }
}

struct DirectAuthoringValue<'a> {
    package: &'a Package,
    value: &'a PropertyValue,
    raw_size: u64,
}

impl Serialize for DirectAuthoringValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.value {
            PropertyValue::Bool(value) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "bool")?;
                map.serialize_entry("value", value)?;
                map.end()
            }
            PropertyValue::Int(value) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "int")?;
                map.serialize_entry("value", &DecimalStr(*value))?;
                map.end()
            }
            PropertyValue::UInt(value) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "uint")?;
                map.serialize_entry("value", &DecimalStr(*value))?;
                map.end()
            }
            PropertyValue::Float(value) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "float")?;
                map.serialize_entry("value", &JsonF64(f64::from(*value)))?;
                map.end()
            }
            PropertyValue::Double(value) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "double")?;
                map.serialize_entry("value", &JsonF64(*value))?;
                map.end()
            }
            PropertyValue::Name(name) => {
                let resolved = resolve_name_cow(self.package, *name);
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "name")?;
                map.serialize_entry("value", resolved.as_ref())?;
                map.end()
            }
            PropertyValue::Enum(name) => {
                let resolved = resolve_name_cow(self.package, *name);
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "enum")?;
                map.serialize_entry("value", resolved.as_ref())?;
                map.end()
            }
            PropertyValue::String(value) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "string")?;
                map.serialize_entry("value", value)?;
                map.end()
            }
            PropertyValue::Text(text) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "text")?;
                map.serialize_entry("value", &text.source)?;
                map.end()
            }
            PropertyValue::Vector(vector) => {
                let mut map = serializer.serialize_map(Some(4))?;
                map.serialize_entry("kind", "vector")?;
                map.serialize_entry("x", &vector.x)?;
                map.serialize_entry("y", &vector.y)?;
                map.serialize_entry("z", &vector.z)?;
                map.end()
            }
            PropertyValue::IntPoint(point) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "struct")?;
                map.serialize_entry(
                    "fields",
                    &IntPointAuthoringFields {
                        x: point.x,
                        y: point.y,
                    },
                )?;
                map.end()
            }
            PropertyValue::DataTableRowHandle(handle) => {
                let table = resolve_object_ref(self.package, handle.table);
                let row = resolve_name_cow(self.package, handle.row_name);
                let mut map = serializer.serialize_map(Some(3))?;
                map.serialize_entry("kind", "row_reference")?;
                map.serialize_entry("tableObjectPath", &table)?;
                map.serialize_entry("rowName", row.as_ref())?;
                map.end()
            }
            PropertyValue::ObjectRef(index) => {
                let resolved = resolve_object_ref(self.package, *index);
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "object_ref")?;
                map.serialize_entry("value", &resolved)?;
                map.end()
            }
            PropertyValue::Guid(guid) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "guid")?;
                map.serialize_entry("value", &DecimalStr(*guid))?;
                map.end()
            }
            PropertyValue::SoftObjectPath(path) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "soft_object_path")?;
                map.serialize_entry("value", path)?;
                map.end()
            }
            PropertyValue::Array(values) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "array")?;
                map.serialize_entry(
                    "values",
                    &DirectAuthoringValues {
                        package: self.package,
                        values,
                    },
                )?;
                map.end()
            }
            PropertyValue::Set(values) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "set")?;
                map.serialize_entry(
                    "values",
                    &DirectAuthoringValues {
                        package: self.package,
                        values,
                    },
                )?;
                map.end()
            }
            PropertyValue::Map(entries) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "map")?;
                map.serialize_entry(
                    "entries",
                    &DirectAuthoringMapEntries {
                        package: self.package,
                        entries,
                    },
                )?;
                map.end()
            }
            PropertyValue::Struct(stream) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "struct")?;
                map.serialize_entry(
                    "fields",
                    &DirectAuthoringFields {
                        package: self.package,
                        records: &stream.records,
                    },
                )?;
                map.end()
            }
            PropertyValue::Raw { reason } => {
                let mut map = serializer.serialize_map(Some(3))?;
                map.serialize_entry("kind", "unsupported")?;
                map.serialize_entry("reason", raw_reason_str(reason))?;
                map.serialize_entry("byteSize", &self.raw_size)?;
                map.end()
            }
        }
    }
}

struct IntPointAuthoringFields {
    x: i32,
    y: i32,
}

impl Serialize for IntPointAuthoringFields {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(2))?;
        seq.serialize_element(&IntPointAuthoringField {
            name: "X",
            value: self.x,
        })?;
        seq.serialize_element(&IntPointAuthoringField {
            name: "Y",
            value: self.y,
        })?;
        seq.end()
    }
}

struct IntPointAuthoringField {
    name: &'static str,
    value: i32,
}

impl Serialize for IntPointAuthoringField {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(3))?;
        map.serialize_entry("name", self.name)?;
        map.serialize_entry("typeName", "IntProperty")?;
        map.serialize_entry("value", &IntAuthoringValue(self.value))?;
        map.end()
    }
}

struct IntAuthoringValue(i32);

impl Serialize for IntAuthoringValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("kind", "int")?;
        map.serialize_entry("value", &DecimalStr(self.0))?;
        map.end()
    }
}

struct DirectAuthoringValues<'a> {
    package: &'a Package,
    values: &'a [PropertyValue],
}

impl Serialize for DirectAuthoringValues<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.values.len()))?;
        for value in self.values {
            seq.serialize_element(&DirectAuthoringValue {
                package: self.package,
                value,
                raw_size: 0,
            })?;
        }
        seq.end()
    }
}

struct DirectAuthoringMapEntries<'a> {
    package: &'a Package,
    entries: &'a [uasset_parser::property::MapEntry],
}

impl Serialize for DirectAuthoringMapEntries<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.entries.len()))?;
        for entry in self.entries {
            seq.serialize_element(&DirectAuthoringMapEntry {
                package: self.package,
                entry,
            })?;
        }
        seq.end()
    }
}

struct DirectAuthoringMapEntry<'a> {
    package: &'a Package,
    entry: &'a uasset_parser::property::MapEntry,
}

impl Serialize for DirectAuthoringMapEntry<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry(
            "key",
            &DirectAuthoringValue {
                package: self.package,
                value: &self.entry.key,
                raw_size: 0,
            },
        )?;
        map.serialize_entry(
            "value",
            &DirectAuthoringValue {
                package: self.package,
                value: &self.entry.value,
                raw_size: 0,
            },
        )?;
        map.end()
    }
}

#[derive(Serialize)]
pub(super) struct UassetTraceOutput {
    pub(super) event: &'static str,
    pub(super) operation: &'static str,
    #[serde(rename = "readMs")]
    pub(super) read_ms: f64,
    #[serde(rename = "parseHeaderMs")]
    pub(super) parse_header_ms: f64,
    #[serde(rename = "decodeExportsMs")]
    pub(super) decode_exports_ms: f64,
    #[serde(rename = "serializeMs")]
    pub(super) serialize_ms: f64,
    #[serde(rename = "inputBytes")]
    pub(super) input_bytes: usize,
    #[serde(rename = "outputBytes")]
    pub(super) output_bytes: usize,
    #[serde(rename = "exportCount")]
    pub(super) export_count: usize,
    #[serde(rename = "rowCount")]
    pub(super) row_count: usize,
}

#[derive(Serialize)]
pub(super) struct UassetCatalogTraceOutput {
    pub(super) event: &'static str,
    pub(super) operation: &'static str,
    #[serde(rename = "enumerateMs")]
    pub(super) enumerate_ms: f64,
    #[serde(rename = "scanMs")]
    pub(super) scan_ms: f64,
    #[serde(rename = "writeCacheMs")]
    pub(super) write_cache_ms: f64,
    #[serde(rename = "serializeMs")]
    pub(super) serialize_ms: f64,
    #[serde(rename = "scannedAssets")]
    pub(super) scanned_assets: usize,
    #[serde(rename = "cacheHits")]
    pub(super) cache_hits: usize,
    #[serde(rename = "tablesFound")]
    pub(super) tables_found: usize,
    #[serde(rename = "outputBytes")]
    pub(super) output_bytes: usize,
}

pub(super) fn trace_enabled() -> bool {
    std::env::var_os("UE_SHED_UASSET_TRACE").is_some_and(|value| value == "1")
}

pub(super) fn emit_trace(trace: &UassetTraceOutput) {
    if let Ok(rendered) = serde_json::to_string(trace) {
        eprintln!("{rendered}");
    }
}

pub(super) fn emit_catalog_trace(trace: &UassetCatalogTraceOutput) {
    if let Ok(rendered) = serde_json::to_string(trace) {
        eprintln!("{rendered}");
    }
}
