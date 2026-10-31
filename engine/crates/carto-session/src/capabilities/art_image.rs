//! Placed images on pages (#874): put a PNG, JPEG or TIFF on a page as a
//! package asset (identical bytes share one asset; the node records its sha256),
//! read it with its effective resolution, and crop it. Positions and sizes
//! are page points, y down; crops are source pixels from the image's
//! top-left. Colour management of the image's ICC profile is M5-24's: the
//! profile's name is recorded only. Relinking, replacing and collecting
//! unused assets are #913's.

use super::prelude::*;

const CROP: Parameter = arg(
    "crop_px",
    ValueType::Array {
        of: &ValueType::Number,
    },
    Unit::Pixels,
    "[x, y, w, h] of the source pixels shown, from the image's top-left: inside the image and at least one pixel a side.",
);

const TESTS: &[&str] = &[
    "art_image_adapters_match_session_and_one_history_step",
    "art_image_rows_refuse_bad_files_and_crops_without_a_change",
    "a_jpeg_is_placed_cropped_and_undone_in_single_steps",
    "identical_bytes_share_one_asset_and_different_bytes_get_a_free_name",
    "a_page_export_draws_the_cropped_quadrant_in_place",
    "an_image_is_placed_cropped_and_read_from_the_cli",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.image.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Put a PNG, JPEG or TIFF file on a page as one undo step: its bytes become a package asset (identical bytes reuse the asset they match; for a saved document the asset is written into <package>/assets/ at once, and undo removes the image but not the asset), and the image node records the asset's sha256, its pixel size, the ICC profile name it carries (recorded only, drawn without colour management until M5-24) and the file name. Only 8-bit grey, RGB, RGBA or palette images up to 16384 pixels a side and 100 megapixels are placed; anything else is refused at path with nothing added. Without a size the crop is placed at the resolution the file declares (72 ppi when none), shrunk to fit the margin box; with only a width or a height the other follows the crop's aspect.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            arg(
                "path",
                ValueType::Path,
                Unit::None,
                "The PNG, JPEG or TIFF file, an absolute local path of at most 512 MiB.",
            ),
            opt(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[x, y] of the image's top-left corner from the trim box's top-left, y down; the page's margin box's top-left when omitted.",
            ),
            opt(
                "width_pt",
                ValueType::Number,
                Unit::Points,
                "The box's width, more than 0 and at most 57600; the height follows the crop's aspect unless height_pt is given too.",
            ),
            opt(
                "height_pt",
                ValueType::Number,
                Unit::Points,
                "The box's height, more than 0 and at most 57600; the width follows the crop's aspect unless width_pt is given too.",
            ),
            Parameter {
                required: false,
                doc: "[x, y, w, h] of the source pixels shown, from the image's top-left; the whole image when omitted.",
                ..CROP
            },
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The node's name; the file's stem when omitted.",
            ),
            opt(
                "fill",
                ValueType::Color,
                Unit::None,
                "Solid fill under the image, seen through transparent pixels; none when omitted.",
            ),
            opt(
                "stroke",
                ValueType::Color,
                Unit::None,
                "A border drawn over the image; none when omitted.",
            ),
            opt(
                "stroke_width_pt",
                ValueType::Number,
                Unit::Points,
                "The border's width; 1 pt when a stroke is given without it. Needs stroke.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position among the page's items, bottom first; on top when omitted.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/ArtRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: false,
        undoable: true,
        owner: "#874",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_image", "Session.add_image_bytes"],
            ffi: &["Engine.art_add_image"],
            cli: &["art add image"],
            native: &[
                "LayoutWorkspaceModel.placeImages",
                "LayoutWorkspaceModel.dropImages",
                "MapWindowController.placeImage",
                "PlaceImage",
            ],
        },
    },
    Capability {
        id: "art.image.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "One placed image: its record (box, transform, appearance, page and index, page bounds) and its image details: the asset's name, whether the package holds it, its sha256, the source's pixel size, the crop, the box's size on the page and its transform to the page (through the groups it is in), the effective resolution in pixels per inch (the crop over the box's page size), the ICC profile name and the file name it was placed from.",
        arguments: &[arg(
            "art_id",
            ValueType::String,
            Unit::None,
            "The image's id (a UUID), as art.tree.list reports it.",
        )],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/ImageRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#874",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.image_get"],
            ffi: &["Engine.art_image_get"],
            cli: &["art get"],
            native: &["LayoutWorkspaceModel.imageRecord", "LayoutImageInspector"],
        },
    },
    Capability {
        id: "art.image.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Crop a placed image as one undo step. By default the pixels keep their size and place on the page: the box takes the crop's size at the current scale and moves by what is cut from its top and left; keep_scale false keeps the box and stretches the crop to fill it. Its size, position, fill and stroke are art.node.set's. Unchanged when nothing changes; refused while the node is locked, for a node that is not an image, and for a crop outside the pixels.",
        arguments: &[
            arg(
                "art_id",
                ValueType::String,
                Unit::None,
                "The image's id (a UUID), as art.tree.list reports it.",
            ),
            CROP,
            opt(
                "keep_scale",
                ValueType::Boolean,
                Unit::None,
                "Keep the pixels' size and place on the page, resizing and moving the box with the crop; true when omitted.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#874",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_image_crop"],
            ffi: &["Engine.art_image_set"],
            cli: &["art crop"],
            native: &[
                "LayoutWorkspaceModel.setCrop",
                "LayoutWorkspaceModel.commitCropDrag",
                "LayoutImageInspector",
            ],
        },
    },
];
