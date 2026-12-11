//! `@exact/photos`: Permissionless system Photo Pickers (`PHPickerViewController` /
//! Android Photo Picker), system camera-sheet intents, and full image+video library
//! queries with strict Android `MediaStore` URI validation (LLP 1172.008.000 §3.5).
#![forbid(unsafe_code)]

pub mod native;
#[cfg(test)]
mod tests;

use exact_module_doubles::{L1Reducer, ReducerEffect, ReducerInput, ReducerState, StepEnv};
use exact_module_schema::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;

pub const PACKAGE_ID: &str = "@exact/photos";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MediaKind {
    Image,
    Video,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhotosError {
    Destroyed,
    UnsafeMediaUri(String),
    UnsupportedMime(String),
    FileTooLarge { bytes: u64, limit: u64 },
    SelectionLimitExceeded { count: usize, limit: usize },
    InvalidAssetId(String),
    Io(String),
    Cancelled,
}

/// Strictly validates Android `MediaStore` and Photo Picker URIs, closing exact2's
/// arbitrary `content://` read bug (LLP 1172.008.000 §3.5).
pub fn validate_android_media_uri(uri: &str) -> Result<MediaKind, PhotosError> {
    if uri.contains("..")
        || uri.contains('?')
        || uri.contains('#')
        || uri.contains('\\')
        || uri.contains('%')
        || uri
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || b.is_ascii_whitespace())
    {
        return Err(PhotosError::UnsafeMediaUri(uri.into()));
    }
    if let Some(id) = uri.strip_prefix("content://media/external/images/media/") {
        if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(MediaKind::Image);
        }
    }
    if let Some(id) = uri.strip_prefix("content://media/external/video/media/") {
        if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(MediaKind::Video);
        }
    }
    if let Some(rest) = uri.strip_prefix("content://media/picker/") {
        let segs: Vec<&str> = rest.split('/').collect();
        if segs.len() == 4
            && !segs[0].is_empty()
            && segs[0].bytes().all(|b| b.is_ascii_digit())
            && segs[1] == "com.android.providers.media.photopicker"
            && segs[2] == "media"
            && !segs[3].is_empty()
            && segs[3].bytes().all(|b| b.is_ascii_digit())
        {
            return Ok(MediaKind::Image);
        }
    }
    Err(PhotosError::UnsafeMediaUri(uri.into()))
}

/// Session-scoped photo request tracker managing cancellable image requests (`PHImageRequestID`)
/// and deterministic `destroy()` teardown.
#[derive(Default)]
pub struct PhotosSession {
    destroyed: bool,
    in_flight_requests: BTreeSet<u64>,
}

impl PhotosSession {
    pub fn begin_load(
        &mut self,
        request_id: u64,
        android_uri: Option<&str>,
    ) -> Result<(), PhotosError> {
        if self.destroyed {
            return Err(PhotosError::Destroyed);
        }
        if let Some(uri) = android_uri {
            validate_android_media_uri(uri)?;
        }
        self.in_flight_requests.insert(request_id);
        Ok(())
    }

    pub fn cancel_load(&mut self, request_id: u64) -> bool {
        self.in_flight_requests.remove(&request_id)
    }

    pub fn in_flight_count(&self) -> usize {
        self.in_flight_requests.len()
    }

    pub fn destroy(&mut self) {
        self.destroyed = true;
        self.in_flight_requests.clear();
    }
}

pub fn schema() -> ModuleSchema {
    ModuleSchema {
        package_id: PACKAGE_ID.into(),
        kind: ModuleKind::FirstParty,
        version: "0.1.0".into(),
        doc: "Permissionless Photo Picker, system camera sheet, and image/video library queries."
            .into(),
        allowed_profiles: vec![],
        coordinators: vec![],
        shapes: vec![ShapeDecl {
            name: "PhotoAsset".into(),
            fields: vec![
                FieldDecl {
                    name: "id".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(256),
                    },
                    optional: false,
                    doc: "Stable asset identifier.".into(),
                },
                FieldDecl {
                    name: "kind".into(),
                    ty: TypeRef::Named {
                        name: "MediaKind".into(),
                    },
                    optional: false,
                    doc: "Image or video asset kind.".into(),
                },
            ],
            doc: "Picked or queried media library asset.".into(),
        }],
        enums: vec![EnumDecl {
            name: "MediaKind".into(),
            members: vec!["image".into(), "video".into()],
            doc: "Photo library media kind.".into(),
        }],
        slices: vec![
            SliceDecl {
                name: "picker".into(),
                link_unit: "exact_pkg_photos_picker".into(),
                shared_rust_core: Some("exact-pkg-photos".into()),
                host_services: vec!["image-handle".into()],
                grants: vec![],
                contributions: vec![],
                required_config_keys: vec![],
                doc: "Permissionless system Photo Picker and camera sheet.".into(),
            },
            SliceDecl {
                name: "library".into(),
                link_unit: "exact_pkg_photos_library".into(),
                shared_rust_core: Some("exact-pkg-photos".into()),
                host_services: vec!["image-handle".into()],
                grants: vec![GrantSpec::Capability {
                    name: "photos.library".into(),
                }],
                contributions: vec![
                    BundleContribution::InfoPlist {
                        key: "NSPhotoLibraryUsageDescription".into(),
                        value: "Read photos and videos from your library.".into(),
                    },
                    BundleContribution::AndroidPermission {
                        name: "android.permission.READ_MEDIA_IMAGES".into(),
                    },
                    BundleContribution::AndroidPermission {
                        name: "android.permission.READ_MEDIA_VIDEO".into(),
                    },
                ],
                required_config_keys: vec![],
                doc: "Full photo and video library enumeration.".into(),
            },
        ],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: vec![Target::Ios, Target::Macos, Target::Android, Target::Web],
            targets: vec![
                TargetSupport {
                    target: Target::Ios,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("PHPickerAndPhotoKit".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Macos,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("PHPickerAndPhotoKit".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Android,
                    supported: true,
                    min_os: None,
                    refusal_reason: Some(
                        "Android serves the system photo picker only; library access has no Android adapter.".into(),
                    ),
                    binding: Some("AndroidPhotoPickerAndMediaStore".into()),
                    predicates: vec![SupportPredicate {
                        field: SLICE_PREDICATE.into(),
                        allowed_values: vec!["picker".into()],
                    }],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Web,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("WebFileInputPicker".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Unattended,
                },
                TargetSupport {
                    target: Target::Tvos,
                    supported: false,
                    min_os: None,
                    refusal_reason: Some("No local photo library on tvOS.".into()),
                    binding: None,
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Linux,
                    supported: false,
                    min_os: None,
                    refusal_reason: Some("Use documents file picker on Linux.".into()),
                    binding: None,
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Windows,
                    supported: false,
                    min_os: None,
                    refusal_reason: Some("Use documents file picker on Windows.".into()),
                    binding: None,
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
            ],
            contributions: vec![],
            required_config_keys: vec![],
        }],
        operations: vec![
            OperationDecl {
                name: "pickMedia".into(),
                slice: "picker".into(),
                affinity: ExecutionAffinity::Main,
                sync_from_owner: false,
                args: vec![],
                result: TypeRef::List {
                    item: Box::new(TypeRef::Named {
                        name: "PhotoAsset".into(),
                    }),
                    max_len: Some(64),
                },
                errors: vec!["Cancelled".into()],
                resources: vec![ResourceKey::new(PACKAGE_ID, "picker-sheet")],
                coordinators: vec![],
                contention: ContentionPolicy::Busy,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![],
                requires_user_activation: true,
                requires_foreground: true,
                doc: "Present permissionless OS photo and video picker.".into(),
            },
            OperationDecl {
                name: "queryLibrary".into(),
                slice: "library".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![],
                result: TypeRef::List {
                    item: Box::new(TypeRef::Named {
                        name: "PhotoAsset".into(),
                    }),
                    max_len: Some(500),
                },
                errors: vec!["GrantDenied".into()],
                resources: vec![],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![GrantSpec::Capability {
                    name: "photos.library".into(),
                }],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "Query images and videos from the device photo library.".into(),
            },
        ],
        published_values: vec![],
        streams: vec![],
        views: vec![],
        activation_roots: vec![],
    }
}

#[derive(Clone, Default)]
pub struct PhotosReducer;

impl L1Reducer for PhotosReducer {
    fn initial_state(&self) -> ReducerState {
        ReducerState {
            session: json!({}),
            durable: json!({ "assets": [{ "id": "asset-1", "kind": "image" }] }),
        }
    }

    fn step(
        &self,
        state: &ReducerState,
        input: &ReducerInput,
        _env: &StepEnv,
    ) -> (ReducerState, Vec<ReducerEffect>) {
        let next = state.clone();
        match input {
            ReducerInput::Call {
                request_id,
                operation,
                ..
            } if operation == "pickMedia" || operation == "queryLibrary" => (
                next,
                vec![ReducerEffect::Reply {
                    request_id: *request_id,
                    result: Ok(state.durable["assets"].clone()),
                }],
            ),
            _ => (next, vec![]),
        }
    }
}
