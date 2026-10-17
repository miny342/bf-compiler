//! Source-only storage experiment: global array elements start at a power-of-
//! two stride. CIR itself remains ordinary flat storage, with explicit holes.
//! Local values, parameter/return sizes and source-level len remain unpadded.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct RecordLayout {
    pub width: usize,
    pub stride: usize,
    length: usize,
}

impl RecordLayout {
    pub fn storage_cells(self) -> usize {
        self.stride * self.length
    }

    pub fn encode(self, logical: usize) -> usize {
        (logical / self.width) * self.stride + logical % self.width
    }
}

pub(super) fn layout(program: &HirProgram, ty: TypeId, enabled: bool) -> Option<RecordLayout> {
    if !enabled {
        return None;
    }
    let TypeKind::Array { element, length } = *program.types.kind(ty) else {
        return None;
    };
    let width = program.types.cells(element);
    // Records wider than a page retain the original lowering and fallback.
    // Already-aligned arrays have exactly the same CIR as before this trial.
    if !(2..=256).contains(&width) || width.is_power_of_two() || length == 0 {
        return None;
    }
    Some(RecordLayout {
        width,
        stride: width.next_power_of_two(),
        length,
    })
}

impl FunctionLowerer<'_, '_> {
    pub(super) fn global_record_layout(&self, region: AggregateRegion) -> Option<RecordLayout> {
        if !self.record_alignment {
            return None;
        }
        let AggregateRegion::Global(id) = region else {
            return None;
        };
        layout(
            self.program,
            self.program.globals[id.index()].ty,
            self.record_alignment,
        )
    }

    pub(super) fn global_record_index(&self, region: AggregateRegion, logical: usize) -> usize {
        self.global_record_layout(region)
            .map_or(logical, |layout| layout.encode(logical))
    }
}

#[cfg(test)]
mod tests;
