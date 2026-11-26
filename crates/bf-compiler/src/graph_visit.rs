//! Iterative depth-first traversal of function calls.

#[derive(Clone, Copy, Default)]
pub(crate) enum VisitState {
    #[default]
    Unvisited,
    Visiting,
    Finished,
}

pub(crate) enum Visit<Node> {
    Enter(Node),
    Leave(Node),
}
