//! Narrow OpenFileGDB adapter. All pointers belong to an isolated, live
//! read-only dataset. C string lists and groups are released on every return.
use super::*;
use gdal::{
    Dataset,
    vector::{Defn, Geometry},
};
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString, c_char},
    ptr::null_mut,
};

pub(super) const SOURCE_ID: &str = "gdb_objectid";

struct Names(*mut *mut c_char);
impl Drop for Names {
    fn drop(&mut self) {
        // SAFETY: GDAL returns an owned string list, possibly null.
        unsafe { gdal_sys::CSLDestroy(self.0) }
    }
}
impl Names {
    fn read(&self) -> Result<Vec<String>> {
        if self.0.is_null() {
            return Ok(vec![]);
        }
        // SAFETY: this owned, null-terminated list stays live for both calls.
        let len = unsafe { gdal_sys::CSLCount(self.0) };
        if !(0..=128).contains(&len) {
            return Err(invalid("Excessive FileGDB catalog entries"));
        }
        (0..len)
            .map(|index| {
                // SAFETY: the index is bounded by the list count.
                let name = unsafe { gdal_sys::CSLGetField(self.0, index) };
                if name.is_null() {
                    return Err(invalid("Missing FileGDB catalog entry"));
                }
                // SAFETY: CSLGetField returns a borrowed, nul-terminated string.
                unsafe { CStr::from_ptr(name) }
                    .to_str()
                    .map(str::to_owned)
                    .map_err(|_| invalid("Invalid FileGDB catalog text"))
            })
            .collect()
    }
}
struct Group(gdal_sys::GDALGroupH);
impl Drop for Group {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: one reference returned by GetRootGroup or OpenGroup.
            unsafe { gdal_sys::GDALGroupRelease(self.0) }
        }
    }
}

pub(super) struct Catalog {
    groups: BTreeMap<String, String>,
    relationships: usize,
}

impl Catalog {
    pub(super) fn read(ds: &Dataset) -> Result<Self> {
        // SAFETY: ds outlives the group handles and copied names below.
        let root = Group(unsafe { gdal_sys::GDALDatasetGetRootGroup(ds.c_dataset()) });
        if root.0.is_null() {
            return Err(invalid(
                "OpenFileGDB cannot read the feature dataset catalog",
            ));
        }
        // SAFETY: null options request the standard catalog, and root is live.
        let datasets =
            Names(unsafe { gdal_sys::GDALGroupGetGroupNames(root.0, null_mut()) }).read()?;
        let mut groups = BTreeMap::new();
        for dataset in datasets {
            let c = CString::new(dataset.as_str()).map_err(|_| invalid("Invalid dataset name"))?;
            // SAFETY: borrowed root, valid dataset name, no driver options.
            let folder =
                Group(unsafe { gdal_sys::GDALGroupOpenGroup(root.0, c.as_ptr(), null_mut()) });
            if folder.0.is_null() {
                return Err(invalid("Corrupt or missing feature dataset"));
            }
            // SAFETY: the open group stays live until after copying the names.
            let classes =
                Names(unsafe { gdal_sys::GDALGroupGetVectorLayerNames(folder.0, null_mut()) })
                    .read()?;
            for name in classes {
                if groups.insert(name, dataset.clone()).is_some() {
                    return Err(invalid("Ambiguous FileGDB class names"));
                }
            }
        }
        // SAFETY: the dataset is open. We do not follow relationships.
        let relationships =
            Names(unsafe { gdal_sys::GDALDatasetGetRelationshipNames(ds.c_dataset(), null_mut()) })
                .read()?
                .len();
        Ok(Self {
            groups,
            relationships,
        })
    }

    pub(super) fn describe(
        &self,
        name: &str,
        def: &Defn,
        warnings: &mut Vec<String>,
    ) -> Result<String> {
        warnings.push(format!("Read-only snapshot. Keep {SOURCE_ID} for the source object ID. Coded fields retain raw codes, without constraints. {} relationships detected. No relationship, attachment, topology, style or raster import.",self.relationships));
        for (index, field) in def.fields().enumerate() {
            let name = field.name();
            let alias = field.alternative_name();
            if !alias.is_empty() && alias != name {
                warnings.push(format!(
                    "{name} has alias {alias}. Retaining the field name."
                ))
            }
            // SAFETY: index comes from this live definition's iterator.
            let fld = unsafe { gdal_sys::OGR_FD_GetFieldDefn(def.c_defn(), index as i32) };
            if fld.is_null() {
                return Err(invalid("Invalid FileGDB field definition"));
            }
            // SAFETY: the domain name is borrowed from the field definition.
            let ptr = unsafe { gdal_sys::OGR_Fld_GetDomainName(fld) };
            if !ptr.is_null() {
                // SAFETY: still borrowing def, and the pointer is non-null.
                let domain = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
                if !domain.is_empty() {
                    warnings.push(format!(
                        "{name} uses domain {domain}. Values retain the stored codes."
                    ))
                }
            }
        }
        Ok(self
            .groups
            .get(name)
            .map_or_else(|| name.to_owned(), |group| format!("{group} / {name}")))
    }
}

pub(super) fn curved(g: &Geometry) -> bool {
    // SAFETY: Geometry is live throughout this read-only test. Check for
    // curved containers too, not only visibly nonlinear arcs.
    unsafe { gdal_sys::OGR_G_HasCurveGeometry(g.c_geometry(), 0) != 0 }
}
