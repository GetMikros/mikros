//! Serving the `DeviceManager` channel of each driver while it runs.

use crate::boot_display;
use crate::cache;
use crate::devices::Device;
use crate::publish::{self, Published};
use crate::supervise::{self, Done, Manager};
use alloc::rc::Rc;
use alloc::vec::Vec;
use mikros_manifest::Need;

use mikros_rt::interfaces::__midl::{OwnedHandle, ServerEnd};
use mikros_rt::interfaces::mikros::base::Status;
use mikros_rt::interfaces::mikros::driver::{
    DeviceManager, DeviceManagerAddDeviceRequest, DeviceManagerAddDeviceResponse,
    DeviceManagerAsyncServer, DeviceManagerGetKeptChildResponse,
    DeviceManagerPublishServiceResponse, DeviceManagerRemoveDeviceResponse, DeviceManagerRequest,
    DeviceManagerRequestResetResponse, DeviceManagerRequestResourceRequest,
    DeviceManagerRequestResourceResponse,
};

/// The resource kinds that `RequestResource` creates.
const KIND_MMIO: u32 = 1;
const KIND_IOPORT: u32 = 2;
const KIND_IRQ: u32 = 3;
const KIND_MSI: u32 = 6;
const KIND_BTI: u32 = 8;
/// The hardware ID of PCI host bridges, whose buses' requester IDs a
/// `BTI` resource may cover.
const HOST_BRIDGE: &str = "platform:pci-host-ecam";

/// Serves the `DeviceManager` channel `end` of the driver of device
/// `caller` until it closes, then unregisters the services that the
/// driver published and sets `done`. Each request runs as a task of its
/// own, so that one that waits does not hold up the others.
pub async fn serve(m: Rc<Manager>, caller: u64, end: ServerEnd<DeviceManager>, done: Rc<Done>) {
    use DeviceManagerRequest as R;
    let server = Rc::new(DeviceManagerAsyncServer::new(end, m.reactor.clone()));
    let published = Rc::new(Published::default());

    while let Ok(request) = server.next().await {
        let (m, server, published) = (m.clone(), server.clone(), published.clone());
        m.spawner.clone().spawn(async move {
            let s = server.server();

            let _ = match request {
                R::AddDevice(request, responder) => {
                    // A driver whose device is gone gets no reply: it is
                    // ending, and nothing may be added below that device.
                    let Some(added) = add_device(&m, caller, request).await else {
                        return;
                    };
                    let reply = added.map(|(id, _)| DeviceManagerAddDeviceResponse { id });
                    let replied = responder.reply(s, reply);

                    // Its driver starts, or a kept device's driver gets a
                    // new bus channel, once the bus driver knows its ID,
                    // which it may need to serve `ConnectChild`.
                    match added {
                        Ok((id, Added::Bound)) => {
                            m.spawner.spawn(supervise::supervise(m.clone(), id))
                        }

                        Ok((id, Added::Again)) => {
                            m.spawner.spawn(supervise::reconnect(m.clone(), id))
                        }
                        // It starts once the root partition is decided.
                        Ok((_, Added::Held)) => {}
                        _ => {}
                    }
                    replied
                }

                R::RemoveDevice(request, responder) => {
                    let removed = remove_device(&m, caller, request.id).await;
                    responder.reply(s, removed.map(|()| DeviceManagerRemoveDeviceResponse {}))
                }

                R::PublishService(request, responder) => {
                    let (class, provider) = (request.class, request.provider);
                    let filesystem = class == "filesystem";
                    let id = publish::publish(&m, &published, caller, class, provider).await;
                    if let (Ok(id), true) = (&id, filesystem) {
                        root_file_system(&m, caller, *id);
                    }
                    responder.reply(s, id.map(|id| DeviceManagerPublishServiceResponse { id }))
                }

                R::RequestResource(request, responder) => {
                    let resource = request_resource(&m, caller, &request);
                    let reply =
                        resource.map(|resource| DeviceManagerRequestResourceResponse { resource });
                    responder.reply(s, reply)
                }

                R::RequestReset(_, responder) => {
                    let reset = request_reset(&m, caller).await;
                    responder.reply(s, reset.map(|()| DeviceManagerRequestResetResponse {}))
                }

                R::GetKeptChild(request, responder) => {
                    let kept = m
                        .devices
                        .borrow()
                        .kept_child(caller, &request.name)
                        .map(crate::start::description);

                    let reply = kept
                        .map(|device| DeviceManagerGetKeptChildResponse { device })
                        .ok_or(Status::NotFound);
                    responder.reply(s, reply)
                }
            };
        });
    }

    publish::unregister_all(&m, &published).await;
    crate::volumes::driver_ended(&m, caller).await;
    done.set();
}

/// `RequestReset` of the driver of device `caller`: `ResetChild` for it
/// on the driver of its parent, whose result it is, while the caller
/// keeps running and the device keeps its children; `NOT_SUPPORTED` for
/// a device without a parent (MIKSPEC-0025.R64).
async fn request_reset(m: &Manager, caller: u64) -> Result<(), Status> {
    let client = {
        let devices = m.devices.borrow();

        let parent = devices
            .get(caller)
            .and_then(|d| d.parent)
            .ok_or(Status::NotSupported)?;
        devices
            .get(parent)
            .and_then(|p| p.client.clone())
            .ok_or(Status::BadState)?
    };

    let reset = client.reset_child(caller).await;
    mikros_rt::log!(
        Info,
        "device-manager: the driver of device {caller} asked for its reset: {:?}",
        reset.as_ref().map(|r| r.as_ref().err())
    );
    match reset {
        Ok(result) => result.map(|_| ()),
        Err(_) => Err(Status::PeerClosed),
    }
}

/// What `add_device` did.
#[derive(Clone, Copy)]
enum Added {
    /// Added a new device, and bound a driver to it.
    Bound,
    /// Added a new device and bound a driver to it, which starts once the
    /// root partition is decided, since the device is a candidate.
    Held,

    /// Added a new device, which has no driver.
    Unbound,
    /// Gave back a device that was kept for the restarted driver of its
    /// parent, with its ID, driver and children.
    Again,
}

/// Adds the device of `request` as a child of device `caller`, with the
/// `cache` property when it is a disk or partition, from the storage
/// profiles read again for it, and binds a driver to it, which waits
/// when the device is a candidate for the root partition. A device that
/// was kept for `caller`'s restarted driver, with the same name and
/// hardware IDs, is given back instead. The PCI function that has the
/// boot framebuffer also gets `display:boot-framebuffer` after its own
/// hardware IDs, and the framebuffer's properties, and the boot's EFI
/// system partition `boot_esp` (MIKSPEC-0025.R74). Fails with
/// `INVALID_ARGS` when a hardware ID does not have the form of one, or
/// when the caller gives `boot_esp` itself. Returns its ID and what was
/// done, or None, adding nothing, once device `caller` is gone.
async fn add_device(
    m: &Manager,
    caller: u64,
    request: DeviceManagerAddDeviceRequest,
) -> Option<Result<(u64, Added), Status>> {
    let ids = &request.hardware_ids;

    if !ids.iter().all(|id| mikros_manifest::is_hardware_id(id)) {
        return Some(Err(Status::InvalidArgs));
    }
    // Only the device manager marks the boot's EFI system partition.
    if request.properties.iter().any(|p| p.key == cache::BOOT_ESP) {
        return Some(Err(Status::InvalidArgs));
    }
    let boot = m
        .boot_display
        .as_ref()
        .filter(|boot| boot.is(caller, &request.name));

    let mut hardware_ids = request.hardware_ids;
    if boot.is_some() {
        hardware_ids.push(boot_display::DISPLAY_BOOT_FRAMEBUFFER.into());
    }
    let kept = m
        .devices
        .borrow_mut()
        .take_kept(caller, &request.name, &hardware_ids);

    if let Some(id) = kept {
        return Some(Ok((id, Added::Again)));
    }
    let mut properties: Vec<(alloc::string::String, alloc::string::String)> = request
        .properties
        .into_iter()
        .map(|p| (p.key, p.value))
        .collect();

    if let Some(boot) = boot {
        properties.extend(boot.properties.iter().cloned());
        boot.given.set(boot_display::Given::Function);
    }
    let ids = &hardware_ids;
    let profiles = match cache::applies(ids) {
        true => m.profiles.load(&m.reactor).await.unwrap_or_default(),
        false => Vec::new(),
    };
    let mut devices = m.devices.borrow_mut();
    // The device may have been removed while its driver's request waited.
    devices.get(caller)?;

    if cache::applies(ids) && m.profiles.boot_esp(&properties, caller, &devices) {
        properties.push((cache::BOOT_ESP.into(), "true".into()));
    }
    cache::set(ids, &mut properties, devices.get(caller), &profiles);
    let id = devices.add(
        request.name,
        hardware_ids.clone(),
        properties,
        Some(caller),
        request.resources,
    );

    let bound = devices.bind_device(id, &m.drivers.borrow());
    let added = match (bound, m.profiles.added(id, &devices, bound)) {
        (true, true) => Added::Held,
        (true, false) => Added::Bound,
        (false, _) => Added::Unbound,
    };
    Some(Ok((id, added)))
}

/// When the `filesystem` service with ID `id`, its instance name, that
/// the driver of device `caller` just published is the root partition's,
/// connects to it in a task of its own, for the storage profiles, so
/// that the driver's reply does not wait for it. `publish` already chose
/// the root partition.
fn root_file_system(m: &Rc<Manager>, caller: u64, id: u64) {
    if !m.profiles.is_root(caller) {
        return;
    }

    let m2 = m.clone();
    m.spawner.spawn(async move {
        let instance = alloc::format!("{id}");
        m2.profiles
            .connect(&m2.directory, &m2.reactor, instance)
            .await;
    });
}

/// Removes device `id` for the driver of device `caller`, which must
/// have added it: `NOT_FOUND` when there is no such device, and
/// `ACCESS_DENIED` when its parent is another device.
async fn remove_device(m: &Rc<Manager>, caller: u64, id: u64) -> Result<(), Status> {
    let parent = m.devices.borrow().get(id).map(|d| d.parent);

    match parent {
        None => Err(Status::NotFound),
        Some(parent) if parent != Some(caller) => Err(Status::AccessDenied),
        Some(_) => {
            supervise::remove(m.clone(), id).await;
            Ok(())
        }
    }
}

/// The resource that `request` asks for, for the driver of device
/// `caller`. Fails with `ACCESS_DENIED` unless the driver's manifest
/// needs `bus`, and with `INVALID_ARGS` for kinds other than `MMIO`,
/// `IOPORT`, `IRQ`, `MSI` and `BTI`. A `BTI` resource also needs `dma`,
/// and only covers requester IDs of a host bridge's buses.
fn request_resource(
    m: &Manager,
    caller: u64,
    request: &DeviceManagerRequestResourceRequest,
) -> Result<OwnedHandle, Status> {
    let devices = m.devices.borrow();

    let device = devices.get(caller).ok_or(Status::BadState)?;
    let bound = device.driver.as_ref().ok_or(Status::BadState)?;
    let drivers = m.drivers.borrow();
    let driver = drivers.iter().find(|d| &d.name == bound);
    let driver = driver.ok_or(Status::BadState)?;
    if !driver.needs.contains(&Need::Bus) {
        return Err(Status::AccessDenied);
    }

    let (kind, base, size) = (request.kind, request.base, request.size);
    if ![KIND_MMIO, KIND_IOPORT, KIND_IRQ, KIND_MSI, KIND_BTI].contains(&kind) {
        return Err(Status::InvalidArgs);
    }
    if kind == KIND_MMIO && !may_map(m, &driver.name, base, size) {
        return Err(Status::AccessDenied);
    }

    if kind == KIND_BTI {
        let (first, end) = requester_ids(device).ok_or(Status::AccessDenied)?;
        let covered = base
            .checked_add(size)
            .is_some_and(|e| base >= first && e <= end);
        if !driver.needs.contains(&Need::Dma) || !covered {
            return Err(Status::AccessDenied);
        }
    }
    m.starter.request(kind, base, size, request.shared)
}

/// The driver of the ACPI server, which alone gets the memory of ACPI.
const ACPI_SERVER: &str = "acpi";

/// Whether the driver `driver` may have `size` bytes of MMIO at `base`:
/// the `AcpiReclaimable` and `AcpiNvs` memory only the ACPI server, and
/// `Reserved` and `FirmwareRuntimeMmio` memory only the ACPI server or
/// within device memory that an ACPI table names (MIKSPEC-0011.R34).
fn may_map(m: &Manager, driver: &str, base: u64, size: u64) -> bool {
    let end = base.saturating_add(size);
    let overlaps = |&(start, len): &(u64, u64)| start < end && base < start.saturating_add(len);
    let within = |&(start, len): &(u64, u64)| start <= base && end <= start.saturating_add(len);

    if driver == ACPI_SERVER {
        return true;
    }
    if m.acpi_memory.iter().any(overlaps) {
        return false;
    }
    !m.reserved_memory.iter().any(overlaps) || m.device_memory.iter().any(within)
}

/// The requester IDs of the buses of `device`, from the first to the one
/// after the last, when it is a PCI host bridge: those of every device
/// and function of its buses from `bus_start` to `bus_end`, which start
/// at `(segment << 16) | (bus_start << 8)`.
fn requester_ids(device: &Device) -> Option<(u64, u64)> {
    if !device.hardware_ids.iter().any(|id| id == HOST_BRIDGE) {
        return None;
    }

    let property = |key: &str| {
        let (_, value) = device.properties.iter().find(|(k, _)| k == key)?;
        value.parse::<u64>().ok()
    };
    let segment = property("segment")?;
    let (start, end) = (property("bus_start")?, property("bus_end")?);
    let first = (segment << 16) | (start << 8);
    let count = end.checked_sub(start)?.checked_add(1)? << 8;
    Some((first, first + count))
}
