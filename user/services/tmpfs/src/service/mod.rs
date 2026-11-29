//! The temporary file system: a system service that keeps a file system
//! in memory and provides it as `mikros.fs.Filesystem`, and the budgets
//! that its files are charged to as `mikros.fs.TemporaryFilesystem`. The
//! directory connects to it only clients with the protocols' permission.

mod budget;
mod file;
mod fs;
mod node;
mod paged;
mod watch;
use crate::service::fs::Fs;

use alloc::rc::Rc;
use mikros_rt::exec::Executor;
use mikros_rt::interfaces::__midl::ServerEnd;
use mikros_rt::interfaces::mikros::process::HandleRole;
use mikros_rt::interfaces::mikros::service::{
    DirectoryAsyncClient, ProviderAsyncServer, ProviderRequest,
};
use mikros_rt::{PANIC_EXIT_CODE, managed, sys};

mikros_rt::raw_main!(main);

/// The protocols the service provides.
const PROTOCOL: &str = "mikros.fs.Filesystem";
const TEMPORARY: &str = "mikros.fs.TemporaryFilesystem";

fn main(bootstrap: sys::Handle, _arg2: u64) -> i64 {
    let Ok(mut executor) = Executor::new() else {
        return PANIC_EXIT_CODE;
    };
    let reactor = executor.reactor().clone();
    let spawner = executor.spawner().clone();
    let received = executor.block_on(managed::receive_async(bootstrap, reactor.clone(), |_| {}));
    let Ok(mut managed) = received else {
        return PANIC_EXIT_CODE;
    };

    let Some(at) = managed
        .handles
        .iter()
        .position(|h| h.role == HandleRole::Provider)
    else {
        return PANIC_EXIT_CODE;
    };

    let provider = managed.handles.remove(at).handle;
    let directory = DirectoryAsyncClient::new(managed.header.directory, reactor.clone());
    let fs = Rc::new(Fs::new(directory, reactor.clone(), spawner.clone()));
    // Times are UTC once the time service runs; the header, and with it
    // the process handle, stays for as long as the process runs.
    let process = managed.header.process.raw();
    let (clock_fs, clock_reactor) = (fs.clone(), reactor.clone());

    spawner.spawn(async move {
        crate::service::fs::take_time_page(&clock_fs.directory, clock_reactor, process).await;
    });
    let provider = ProviderAsyncServer::new(ServerEnd::new(provider), reactor);

    executor.block_on(async {
        while let Ok(ProviderRequest::Connect(c)) = provider.next().await {
            // Other protocols and named instances are not ours; dropping
            // the server end closes the connection.
            if c.instance.is_some() {
                continue;
            }

            if c.protocol == PROTOCOL {
                let end = ServerEnd::new(c.server);
                spawner.spawn(crate::service::fs::serve_filesystem(fs.clone(), end));
            } else if c.protocol == TEMPORARY {
                spawner.spawn(crate::service::budget::serve(
                    fs.clone(),
                    ServerEnd::new(c.server),
                ));
            }
        }
    });

    PANIC_EXIT_CODE
}
