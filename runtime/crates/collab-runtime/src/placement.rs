//! Local placement command validation (RM4.2 item 1 split).

use super::*;
use crate::overlay::MaterializedCowReads;

pub(crate) fn validate_local_placement_command(
    reads: MaterializedCowReads<'_>,
    component_id: ComponentId,
    action: &PlacementAction,
) -> Result<()> {
    let kernel = reads.component_kernel;
    let invalid = || CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement);
    // The lifecycle comes from the maintained reduction of the kernel (ADR-0022 decision 8.6). A
    // component that the kernel does not hold has no placement to author.
    if kernel.generic_component(component_id).is_none() {
        return Err(invalid());
    }
    let Some(lifecycle) = kernel.placement_lifecycle(component_id) else {
        return Err(invalid());
    };
    if matches!(lifecycle, ComponentLifecycleState::Tombstoned)
        && !matches!(action, PlacementAction::Restore { .. })
    {
        return Err(CollabError::ComponentKernel(
            ComponentKernelError::ComponentTombstoned,
        ));
    }
    // The local transitions are stricter than the reducer's, which also skips the others with a
    // diagnostic: a host authors an attach of a detached component, a move of an attached one, and
    // a restore of a tombstoned one.
    let valid_transition = match action {
        PlacementAction::Attach { .. } => matches!(lifecycle, ComponentLifecycleState::Detached),
        PlacementAction::Move { .. } => {
            matches!(lifecycle, ComponentLifecycleState::Attached { .. })
        }
        PlacementAction::Detach => matches!(
            lifecycle,
            ComponentLifecycleState::Attached { .. } | ComponentLifecycleState::Detached
        ),
        PlacementAction::Tombstone => !matches!(lifecycle, ComponentLifecycleState::Tombstoned),
        PlacementAction::Restore { .. } => matches!(lifecycle, ComponentLifecycleState::Tombstoned),
    };
    if !valid_transition {
        return Err(invalid());
    }
    // The target, slot, slot-family, root_placeable, minimum, and anchor rows are the reducer's
    // own (BK14): the entry runs against the state the reducer holds, applied and undone in
    // place, and an entry that the reducer would skip is not authored. That dry run needs the
    // kernel mutably, so the step of the transaction runs it right after lowering
    // (`run_command_step`).
    // A host names siblings that are in the target now. The reducer also accepts an anchor that
    // was placed there earlier, which only a remote peer can name.
    if let PlacementAction::Attach {
        target,
        before,
        after,
    }
    | PlacementAction::Move {
        target,
        before,
        after,
    }
    | PlacementAction::Restore {
        target,
        before,
        after,
    } = action
    {
        if !kernel.placement_is_reduced() {
            return Err(invalid());
        }
        for block_ref in [*before, *after] {
            if let BlockRef::Component(id) = block_ref {
                if id == component_id
                    || !kernel
                        .placement_attached_in(id, target)
                        .ok_or_else(invalid)?
                {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}
