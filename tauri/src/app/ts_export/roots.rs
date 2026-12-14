#![cfg(test)]
//! What is exported: the commands' own types and the event payloads.

use specta::datatype::Function;
use specta::Types;

use gazedeck_app::event::{
    ConsumerLeftPayload, DeviceLogPayload, DevicePayload, FrameServerPayload, LiveStatePayload, WarmupPayload, WindowPayload,
};

/// Types and functions that reference them (one `Types`, so ids agree): the one command list plus the event payloads.
pub(super) fn collected() -> (Types, Vec<Function>) {
    let mut types = Types::default();
    let functions = crate::app::commands::gazedeck_commands!(specta::function::collect_functions)(&mut types);
    types.register_mut::<DeviceLogPayload<'static>>();
    types.register_mut::<DevicePayload>();
    types.register_mut::<FrameServerPayload>();
    types.register_mut::<LiveStatePayload<'static>>();
    types.register_mut::<WindowPayload<'static>>();
    types.register_mut::<WarmupPayload>();
    types.register_mut::<ConsumerLeftPayload<'static>>();
    types.register_mut::<gazedeck_app::offline::MapperExportStep>();
    types.register_mut::<gazedeck_app::offline::StudyExportStep>();
    (types, functions)
}

pub(super) fn roots() -> Types {
    collected().0
}
