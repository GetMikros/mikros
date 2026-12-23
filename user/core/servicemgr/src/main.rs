//! The service manager.
//!
//! While it receives its startup transfer, it accepts the process
//! manager's `Bind` requests on the control endpoint that arrives as the
//! `USER` startup handle with ID 0, and serves `Directory` on each
//! connection it binds, to the identity it is bound to. Once started, it
//! keeps init's boot handles, logs through the log among them, reads the
//! service manifests of its boot file system and starts the boot
//! services.

#![no_std]
#![no_main]

extern crate alloc;

mod boot;
mod broker;
mod control;
mod directory;
mod disabled;
mod grants;
mod launch;
mod manage;

mod packages;
mod registrar;
mod root;
mod selftest;
mod services;
mod sources;
mod status;
mod supervisor;

use crate::boot::BootHandles;
use crate::directory::Dir;
use alloc::rc::Rc;
use alloc::vec::Vec;
use mikros_rt::exec::{Executor, Reactor};
use mikros_rt::interfaces::__midl::{OwnedHandle, ServerEnd};

use mikros_rt::interfaces::mikros::fs::NodeAsyncClient;
use mikros_rt::interfaces::mikros::process::{HandleRole, LauncherAsyncClient, StartupHandle};
use mikros_rt::interfaces::mikros::service::{
    ClientIdentity, ProcessDirectory, ProcessDirectoryAsyncServer, ProcessDirectoryBindResponse,
    ProcessDirectoryRequest, ProcessDirectoryRootAvailableResponse,
};
use mikros_rt::{PANIC_EXIT_CODE, log, managed, sys};

mikros_rt::raw_main!(main);

/// The `id` of the control endpoint among the `USER` startup handles.
const CONTROL_ID: u32 = 0;
fn main(bootstrap: sys::Handle, _arg2: u64) -> i64 {
    let Ok(mut executor) = Executor::new() else {
        return PANIC_EXIT_CODE;
    };
    let reactor = executor.reactor().clone();
    let spawner = executor.spawner().clone();
    let dir = Dir::new(reactor.clone(), spawner.clone());
    let control_reactor = reactor.clone();

    let control_dir = dir.clone();
    let control_spawner = spawner.clone();
    let mut control = Some(move |handles: &mut Vec<StartupHandle>| {
        let at = handles
            .iter()
            .position(|h| h.role == HandleRole::User && h.id == CONTROL_ID);
        if let Some(at) = at {
            let end = handles.remove(at).handle;
            control_spawner.spawn(serve_control(end, control_reactor, control_dir));
        }
    });

    let received = executor.block_on(managed::receive_async(
        bootstrap,
        reactor.clone(),
        |handles| {
            if let Some(take) = control.take() {
                take(handles);
            }
        },
    ));

    let Ok(mut managed) = received else {
        // Dropping the partial state closed every handle received.
        return PANIC_EXIT_CODE;
    };
    let mut boot = BootHandles::take(&mut managed.handles);
    if let Some(log) = boot.log() {
        log::set_handle(log.raw());
    }

    boot.make_priority();
    let boot = Rc::new(boot);
    match managed::take_entry(&mut managed.namespace, services::SERVICES) {
        Some((fs, at)) => {
            let fs = NodeAsyncClient::new(fs, reactor.clone());
            // Only these fields leave the header: the rest of it, the
            // process handle that the allocator maps memory with among
            // them, stays open with `managed` while the program runs.
            let header = &mut managed.header;

            let me = ClientIdentity {
                pid: header.pid,
                user: header.user,
                app_id: core::mem::take(&mut header.app_id),
                admin: 0,
                koid: mikros_rt::midl::koid(header.process.raw()).unwrap_or(0),
                portable_checksum: Default::default(),
            };

            let selftest = selftest::requested(managed.header.arguments.raw());
            let launcher = LauncherAsyncClient::new(managed.header.launcher, reactor.clone());

            spawner.spawn(services::start(
                fs,
                at,
                reactor,
                launcher,
                me,
                dir,
                boot.clone(),
                selftest,
            ));
        }

        None => mikros_rt::log!(Error, "the namespace has no {}", services::SERVICES),
    }

    // The control endpoint stays served, and the boot handles, the log
    // among them, stay open.
    executor.block_on(core::future::pending::<()>());
    drop(boot);
    PANIC_EXIT_CODE
}

/// Serves `Bind` and `RootAvailable` on the control endpoint `end` until
/// the process manager closes it.
async fn serve_control(end: OwnedHandle, reactor: Reactor, dir: Rc<Dir>) {
    let server = ProcessDirectoryAsyncServer::new(ServerEnd::<ProcessDirectory>::new(end), reactor);

    while let Ok(request) = server.next().await {
        let _ = match request {
            ProcessDirectoryRequest::Bind(request, responder) => {
                // The binding is active once it is served, before the reply.
                dir.serve(request.directory, request.client);
                responder.reply(server.server(), Ok(ProcessDirectoryBindResponse {}))
            }

            ProcessDirectoryRequest::RootAvailable(request, responder) => {
                let given = dir.give_root(request.usr, request.etc, request.drivers, request.state);
                responder.reply(
                    server.server(),
                    given.map(|()| ProcessDirectoryRootAvailableResponse {}),
                )
            }
        };
    }
}
