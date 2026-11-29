use super::*;
use serde_json::{Value, json};

const FIXTURE: &str = include_str!(
    "../../../../../packages/protocol/contracts/uasset-inspection/v8/fixtures/all-assets.json"
);

#[test]
fn asset_and_property_variants_match_the_shared_inspection_fixture() {
    use PropertyValueOutput::*;

    let assets = vec![
        AssetOutput::DataTable(DataTableOutput {
            object_path: "/Game/Example.Plain".into(),
            row_struct: None,
            parent_tables: vec![],
            row_count: 0,
            rows: vec![],
        }),
        AssetOutput::CompositeDataTable(DataTableOutput {
            object_path: "/Game/Example.Composite".into(),
            row_struct: Some("/Script/Engine.TableRowBase".into()),
            parent_tables: vec!["/Game/Example.Plain".into()],
            row_count: 0,
            rows: vec![],
        }),
        AssetOutput::CurveTable {
            object_path: "/Game/Example.Curve".into(),
            class_path: uasset_parser::asset::CURVETABLE_CLASS.into(),
            properties: vec![],
            row_count: 1,
            curve_rows: vec![CurveRowOutput {
                name: "Curve".into(),
                keys: vec![CurveKeyOutput {
                    time: 0.5,
                    value: f32::NEG_INFINITY,
                }],
            }],
        },
        AssetOutput::StringTable {
            object_path: "/Game/Example.Strings".into(),
            class_path: uasset_parser::asset::STRINGTABLE_CLASS.into(),
            string_table_namespace: "Example".into(),
            string_table_entries: vec![],
        },
        AssetOutput::DataAsset(object("Data", uasset_parser::asset::DATA_ASSET_CLASS)),
        AssetOutput::PrimaryDataAsset(object("Primary", PRIMARY_DATA_ASSET_CLASS)),
        AssetOutput::UObject {
            object: ObjectPropertiesOutput {
                object_guid: Some("00000000-00000001-00000002-00000003".into()),
                properties: vec![
                    property("Values", "ArrayProperty", Array { values: values() }),
                    property(
                        "Opaque",
                        "UnsupportedProperty",
                        Raw {
                            reason: "unsupported type".into(),
                            size: 12,
                        },
                    ),
                ],
                ..object("Object", "/Script/CoreUObject.Object")
            },
            tail_bytes: 0,
        },
        AssetOutput::Skeleton {
            object: object("Skeleton", SKELETON_CLASS),
            bones: vec![BoneOutput {
                name: "root".into(),
                parent_index: -1,
            }],
        },
        AssetOutput::Enum {
            object_path: "/Game/Example.Enum".into(),
            class_path: USERDEFINEDENUM_CLASS.into(),
            enum_cpp_form: enum_cpp_form_name(EnumCppForm::EnumClass),
            enum_entries: vec![EnumEntryOutput {
                name: "Example::Entry".into(),
                value: i64::MAX,
                display_name: Some("Entry".into()),
            }],
        },
        AssetOutput::Struct {
            object_path: "/Game/Example.Struct".into(),
            class_path: USERDEFINEDSTRUCT_CLASS.into(),
            struct_flags: 1,
            struct_fields: vec![StructFieldOutput {
                name: "Field".into(),
                type_name: "StructProperty".into(),
                referenced_path: Some("/Script/CoreUObject.Vector".into()),
                display_name: Some("Field".into()),
            }],
            properties: vec![],
        },
    ];
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    let expected = fixture["assets"].as_array().unwrap();
    assert_eq!(assets.len(), expected.len());
    for (asset, expected) in assets.into_iter().zip(expected) {
        assert_eq!(
            serde_json::to_value(asset).unwrap(),
            *expected,
            "{}",
            expected["kind"]
        );
    }
}

fn object(name: &str, class_path: &str) -> ObjectPropertiesOutput {
    ObjectPropertiesOutput {
        object_path: format!("/Game/Example.{name}"),
        class_path: class_path.into(),
        object_guid: None,
        properties: vec![],
    }
}

fn property(name: &str, type_name: &str, value: PropertyValueOutput) -> PropertyOutput {
    PropertyOutput {
        name: name.into(),
        type_name: type_name.into(),
        value,
    }
}

fn values() -> Vec<PropertyValueOutput> {
    use PropertyValueOutput::*;
    use uasset_parser::property::{TextHistory, TextValue};
    vec![
        Bool { value: true },
        Int { value: i64::MIN },
        Uint { value: u64::MAX },
        Float { value: f32::NAN },
        Double {
            value: f64::INFINITY,
        },
        Name {
            value: "Example".into(),
        },
        Enum {
            value: "Example::Entry".into(),
        },
        String {
            value: "Source".into(),
        },
        text_value_output(&TextValue {
            source: "Unkeyed".into(),
            history: TextHistory::None,
        }),
        text_value_output(&TextValue {
            source: "Label".into(),
            history: TextHistory::Base {
                namespace: "UI".into(),
                key: "Label".into(),
            },
        }),
        Vector {
            x: 16_777_217.25,
            y: f64::NEG_INFINITY,
            z: 0.5,
        },
        IntPoint {
            x: i32::MIN,
            y: i32::MAX,
        },
        DataTableRowHandle {
            table_object_path: None,
            row_name: "None".into(),
        },
        ObjectRef { value: None },
        Guid {
            value: "00000000-00000001-00000002-00000003".into(),
        },
        SoftObjectPath {
            value: "/Game/Example.Object".into(),
        },
        Set {
            values: vec![Float { value: 0.5 }],
        },
        Map {
            entries: vec![MapEntryOutput {
                key: Name {
                    value: "Key".into(),
                },
                value: Double { value: 0.25 },
            }],
        },
        Struct {
            properties: vec![property("Field", "IntProperty", Int { value: 1 })],
        },
        Raw {
            reason: "unsupported type".into(),
            size: 0,
        },
    ]
}

#[test]
fn inspection_error_offsets_preserve_all_bits() {
    let mut error = ErrorOutput::io("example.uasset".into(), "example failure".into());
    error.offset = Some(u64::MAX);
    assert_eq!(
        serde_json::to_value(error.for_inspection()).unwrap(),
        json!({
            "schema_version": 8,
            "status": "error",
            "path": "example.uasset",
            "kind": "io",
            "message": "example failure",
            "field": null,
            "offset": "18446744073709551615"
        }),
    );
}

#[test]
fn streaming_inspect_matches_owned_inspect_output_on_real_fixtures() {
    let fixture_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/unreal-project/Content/Fixture");
    for relative in [
        "Authoring/DT_Scalars.uasset",
        "Authoring/DT_Containers.uasset",
        "Authoring/DT_Structs.uasset",
        "Authoring/DT_LeftReferences.uasset",
        "Authoring/CDT_Scalars.uasset",
        "Audits/Textures/T_Audit_UI_1024x512.uasset",
        "Text/ST_Game.uasset",
        "Text/DA_TextOccurrences.uasset",
    ] {
        let path = fixture_root.join(relative);
        let bytes = std::fs::read(&path).unwrap();
        let package = Package::parse(&bytes).unwrap();
        let path_str = path.to_string_lossy().into_owned();
        let owned = InspectOutput::from_package(path_str.clone(), &bytes, &package);
        let (assets, decode_errors) = decode_package_exports(&bytes, &package, false);
        let direct = streaming::DirectInspectOutput {
            path: &path_str,
            package: &package,
            package_output: package_output_from_package(&package),
            assets: &assets,
            decode_errors: &decode_errors,
        };
        assert_eq!(
            serde_json::to_value(&direct).unwrap(),
            serde_json::to_value(&owned).unwrap(),
            "streaming inspect JSON diverged on {relative}"
        );
    }
}
