//! Experimental raw-cell span intrinsics. They only introduce existing CIR
//! AggregateLoad/Store terminators for dynamic starts, or static copies for known
//! starts. Portal batching is a separate backend choice.
use super::*;

impl FunctionLowerer<'_, '_> {
    fn memory_buffer(
        &mut self,
        place: &HirPlace,
        cells: usize,
    ) -> Result<AggregateRef, ContinuationLoweringError> {
        let ValueLocation::Aggregate(mut buffer) = self.resolve_place(place)? else {
            return Err(invalid_hir(
                Some(self.source.id),
                "memory intrinsic buffer must have a static location",
            ));
        };
        buffer.cells = cells;
        Ok(buffer)
    }

    fn memory_start(
        &mut self,
        place: &HirPlace,
        cells: usize,
    ) -> Result<ValueLocation, ContinuationLoweringError> {
        let root_type = self.variable_type(place.root)?;
        let region = self.aggregate_variable(place.root, self.program.types.cells(root_type))?;
        // Override the selected scalar's size with the span length. The scalar
        // itself is never loaded, and the enclosing row does not limit the span.
        // Keep known offsets static, as for ordinary constant-index accesses.
        self.resolve_region_projections(region, root_type, &place.projections, cells)
    }

    pub(super) fn lower_memory_load(
        &mut self,
        destination: &HirPlace,
        source: &HirPlace,
        cells: usize,
    ) -> Result<(), ContinuationLoweringError> {
        // Evaluate the read address before modifying the buffer. Its indices
        // may read that buffer or call functions with observable effects.
        let start = self.memory_start(source, cells)?;
        let buffer = self.memory_buffer(destination, cells)?;
        match start {
            ValueLocation::Aggregate(source) => {
                self.copy_aggregate(source, buffer);
                Ok(())
            }
            ValueLocation::Dynamic { region, offset, .. } => {
                self.aggregate_load(region, offset, buffer.operand(), cells)
            }
            _ => Err(invalid_hir(
                Some(self.source.id),
                "memory intrinsic start has no aggregate region",
            )),
        }
    }

    pub(super) fn lower_memory_store(
        &mut self,
        destination: &HirPlace,
        source: &HirPlace,
        cells: usize,
    ) -> Result<(), ContinuationLoweringError> {
        // Match assignment evaluation: snapshot the RHS before evaluating the
        // destination index, which may call a function that changes the buffer.
        let buffer = self.memory_buffer(source, cells)?;
        let snapshot = self.temporary_aggregate(cells);
        self.copy_aggregate(buffer, snapshot);
        match self.memory_start(destination, cells)? {
            ValueLocation::Aggregate(destination) => {
                self.copy_aggregate(snapshot, destination);
                Ok(())
            }
            ValueLocation::Dynamic { region, offset, .. } => {
                self.aggregate_store(region, offset, snapshot.operand(), cells)
            }
            _ => Err(invalid_hir(
                Some(self.source.id),
                "memory intrinsic start has no aggregate region",
            )),
        }
    }
}
