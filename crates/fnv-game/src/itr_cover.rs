//! Cell-local NAVM lookup for ITR's actor-cover queries.
use fnv_esm::raw::visit_records;
use fnv_esm::{LoadOrder, Record};
use fnv_nav::graph::area2;
use fnv_nav::load::navm_containing_cell;
use fnv_nav::record::{
    read_navm_mapped, tri_flags, NavMeshRecord, NAVM_INITIALLY_DISABLED, RECORD_DELETED,
};
use fnv_sim::FormId;
use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::game::Game;

/// Retain the winning records by cell, decoding the geometry only on its first query.
pub(crate) struct CoverMeshes(BTreeMap<FormId, Vec<Mesh>>);

struct Mesh {
    form: FormId,
    record: Record,
    decoded: OnceLock<Option<NavMeshRecord>>,
}

/// Index the winning NAVM records' storage cells without decoding triangles.
fn storage_cells(lo: &LoadOrder) -> BTreeMap<u32, u32> {
    let mut cells = BTreeMap::new();
    for (plugin, p) in lo.plugins.iter().enumerate() {
        visit_records(p.nodes.get(1..).unwrap_or_default(), &mut |record, groups| {
            if &record.header.sig != b"NAVM" {
                return;
            }
            let Some(form) = lo.to_global(plugin, record.header.form_id).filter(|&id| {
                lo.winner(id).is_some_and(|(_, winner)| std::ptr::eq(record, winner))
            }) else {
                return;
            };
            if let Some(cell) = navm_containing_cell(lo, plugin, groups) {
                cells.insert(form, cell);
            }
        });
    }
    cells
}

impl CoverMeshes {
    pub(crate) fn build(lo: &LoadOrder, winners: &[(u32, usize, &Record)]) -> Self {
        let mut cells: BTreeMap<FormId, Vec<Mesh>> = BTreeMap::new();
        let mut stored_in = None;
        for &(form, plugin, record) in winners {
            if &record.header.sig != b"NAVM" || record.header.flags & RECORD_DELETED != 0 {
                continue;
            }
            let mut cell = None;
            let read = record.visit_subrecords(|sig, bytes| {
                if sig == b"DATA" {
                    cell = bytes
                        .get(..4)
                        .and_then(|b| b.try_into().ok())
                        .map(u32::from_le_bytes);
                }
            });
            let Some(cell) = read
                .ok()
                .and(cell)
                .filter(|&c| c != 0)
                .and_then(|c| lo.to_global(plugin, c))
                .filter(|&c| lo.winner(c).is_some_and(|(_, cell)| &cell.header.sig == b"CELL"))
                .or_else(|| stored_in.get_or_insert_with(|| storage_cells(lo)).get(&form).copied())
            else {
                continue;
            };
            cells.entry(FormId(cell)).or_default().push(Mesh {
                form: FormId(form),
                record: record.clone(),
                decoded: OnceLock::new(),
            });
        }
        Self(cells)
    }

    pub(crate) fn locate(&self, g: &Game, actor: FormId) -> Option<(FormId, usize)> {
        let cell = g.cell_of(actor)?;
        if !g.loaded_cells.contains(&cell) {
            return None;
        }
        let position = crate::awareness::position(g, actor)?;
        let mut best = None;
        for mesh in self.0.get(&cell)? {
            let enabled = g
                .nav_switches
                .navmeshes
                .get(&mesh.form)
                .copied()
                .unwrap_or(mesh.record.header.flags & NAVM_INITIALLY_DISABLED == 0);
            if !enabled {
                continue;
            }
            // This query uses only local triangle indices and vertices.
            let Some(record) = mesh
                .decoded
                .get_or_init(|| read_navm_mapped(mesh.form.0, 0, &mesh.record, |_| None).ok())
            else {
                continue;
            };
            for (index, triangle) in record.triangles.iter().enumerate() {
                if triangle.flags & tri_flags::DELETED != 0 {
                    continue;
                }
                let [a, b, c] = triangle.v.map(|i| record.vertices.get(usize::from(i)));
                let [Some(&a), Some(&b), Some(&c)] = [a, b, c] else {
                    continue;
                };
                let Some(height) = height_at(position, [a, b, c]) else {
                    continue;
                };
                let dz = (height - position[2]).abs();
                if dz <= 64.0 && best.is_none_or(|(distance, _, _)| dz < distance) {
                    best = Some((dz, mesh.form, index));
                }
            }
        }
        best.map(|(_, mesh, index)| (mesh, index))
    }
}

fn height_at(point: [f32; 3], [a, b, c]: [[f32; 3]; 3]) -> Option<f32> {
    let area = area2(a, b, c);
    if !area.is_finite() || area.abs() < 1e-6 {
        return None;
    }
    let weights = [area2(point, b, c), area2(a, point, c), area2(a, b, point)].map(|w| w / area);
    weights
        .iter()
        .all(|&w| w >= -1e-6)
        .then_some(weights[0] * a[2] + weights[1] * b[2] + weights[2] * c[2])
}
