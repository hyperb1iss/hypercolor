//! Bridge DMA-BUF implicit synchronization to explicit Vulkan submissions.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use ash::{khr, vk};
use wgpu_hal::api::Vulkan;

use super::{CaptureDevice, DmaBufError};

const DMA_BUF_SYNC_READ: u32 = 1;
const DMA_BUF_IOCTL_EXPORT_SYNC_FILE: libc::Ioctl = libc::_IOWR::<SyncFile>(b'b' as u32, 2);
const DMA_BUF_IOCTL_IMPORT_SYNC_FILE: libc::Ioctl = libc::_IOW::<SyncFile>(b'b' as u32, 3);
const SYNC_IOC_FILE_INFO: libc::Ioctl = libc::_IOWR::<SyncFileInfo>(b'>' as u32, 4);

// linux/dma-buf.h defines the same two fields for import and export.
#[repr(C)]
struct SyncFile {
    flags: u32,
    fd: libc::c_int,
}

// linux/sync_file.h. Zero num_fences asks only for the aggregate status.
#[derive(Default)]
#[repr(C)]
struct SyncFileInfo {
    name: [u8; 32],
    status: i32,
    flags: u32,
    num_fences: u32,
    pad: u32,
    sync_fence_info: u64,
}

pub(super) fn wait_for_producer(fd: BorrowedFd<'_>) -> Result<(), DmaBufError> {
    let mut fence = SyncFile {
        flags: DMA_BUF_SYNC_READ,
        fd: -1,
    };
    // SAFETY: the descriptor is borrowed for this ioctl. An export with READ
    // takes a snapshot of the last writer's fence while we own the dequeue.
    if unsafe { libc::ioctl(fd.as_raw_fd(), DMA_BUF_IOCTL_EXPORT_SYNC_FILE, &mut fence) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if fence.fd < 0 {
        return Err(io::Error::other("missing DMA-BUF sync file").into());
    }
    // SAFETY: successful DMA_BUF_IOCTL_EXPORT_SYNC_FILE returns a new descriptor.
    let ready = unsafe { OwnedFd::from_raw_fd(fence.fd) };
    let mut poll = libc::pollfd {
        fd: ready.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // An unsignaled producer fence must not stall the Vulkan queue. Signals
    // interrupting the host wait do not invalidate the producer's layout.
    let deadline = Instant::now() + Duration::from_millis(50);
    let mut timeout = 50;
    loop {
        // SAFETY: poll receives one initialized entry and never retains its address.
        let result = unsafe { libc::poll(&mut poll, 1, timeout) };
        if result > 0 {
            break;
        }
        if result == 0 {
            return Err(DmaBufError::ProducerTimeout);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error.into());
        }
        timeout = i32::try_from(
            deadline
                .saturating_duration_since(Instant::now())
                .as_millis(),
        )
        .expect("remaining timeout fits the original budget");
        if timeout == 0 {
            return Err(DmaBufError::ProducerTimeout);
        }
    }
    // A failed writer also signals the fence, so readability alone is
    // insufficient to establish that the producer finished a valid image.
    let mut info = SyncFileInfo::default();
    // SAFETY: the descriptor remains live, and the zeroed query returns
    // only the fixed-size sync_file_info without any nested pointers.
    if unsafe { libc::ioctl(ready.as_raw_fd(), SYNC_IOC_FILE_INFO, &mut info) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if poll.revents != libc::POLLIN || info.status != 1 {
        return Err(io::Error::other("producer fence failed").into());
    }
    Ok(())
}

fn export_read_fence(
    dma_buf: BorrowedFd<'_>,
    extension: &khr::external_semaphore_fd::Device,
    semaphore: vk::Semaphore,
) -> Result<(), DmaBufError> {
    let info = vk::SemaphoreGetFdInfoKHR::default()
        .semaphore(semaphore)
        .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
    // SAFETY: this binary semaphore was created exportable with SYNC_FD and
    // has a pending signal on the same Vulkan device.
    let raw = unsafe { extension.get_semaphore_fd(&info) }.map_err(DmaBufError::Vulkan)?;
    if raw == -1 {
        // A SYNC_FD of -1 denotes work already complete.
        return Ok(());
    }
    // SAFETY: the exported sync file belongs to us, not to Vulkan.
    let ready = unsafe { OwnedFd::from_raw_fd(raw) };
    let fence = SyncFile {
        flags: DMA_BUF_SYNC_READ,
        fd: ready.as_raw_fd(),
    };
    // SAFETY: both descriptors are borrowed for this call. The kernel takes
    // the fence reference before returning and does not consume either fd.
    if unsafe { libc::ioctl(dma_buf.as_raw_fd(), DMA_BUF_IOCTL_IMPORT_SYNC_FILE, &fence) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

pub(super) fn submit(
    capture: &CaptureDevice,
    dma_buf: BorrowedFd<'_>,
    commands: [wgpu::CommandBuffer; 3],
) -> Result<(), DmaBufError> {
    let queue = capture.queue();
    // SAFETY: both guards borrow handles from the same capture device.
    let device = unsafe { capture.device().as_hal::<Vulkan>() }.ok_or(DmaBufError::DeviceLost)?;
    // SAFETY: no direct Vulkan submit, only wgpu-hal's pending signal list.
    let hal_queue = unsafe { queue.as_hal::<Vulkan>() }.ok_or(DmaBufError::DeviceLost)?;
    let raw = device.raw_device().clone();
    let extension =
        khr::external_semaphore_fd::Device::new(device.shared_instance().raw_instance(), &raw);
    let mut export = vk::ExportSemaphoreCreateInfo::default()
        .handle_types(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
    let info = vk::SemaphoreCreateInfo::default().push_next(&mut export);
    // SAFETY: the adapter advertised binary SYNC_FD export support.
    let semaphore = unsafe { raw.create_semaphore(&info, None) }.map_err(DmaBufError::Vulkan)?;
    let copied = queue.submit(commands);

    // Register only *after* the copy. A concurrent reduction can pick up this
    // signal, but it too is ordered after the copy on our single Vulkan queue.
    hal_queue.add_signal_semaphore(semaphore, None);
    queue.submit([]);
    let result = if hal_queue.remove_signal_semaphore(semaphore) || capture.check().is_err() {
        Err(DmaBufError::DeviceLost)
    } else {
        export_read_fence(dma_buf, &extension, semaphore)
    };
    queue.on_submitted_work_done(move || {
        // SAFETY: the final signal has retired. The queue runs its completion
        // callbacks before releasing the device, including on teardown.
        unsafe { raw.destroy_semaphore(semaphore, None) };
    });
    if result.is_err() && !capture.is_lost() {
        // The producer cannot see unfinished reads without an attached fence.
        // A timeout here would let it overwrite memory still in use. Retire
        // this transfer before returning the fault and abandoning DMA-BUF.
        capture
            .device()
            .poll(wgpu::PollType::Wait {
                submission_index: Some(copied),
                timeout: None,
            })
            .map_err(|_| DmaBufError::DeviceLost)?;
    }
    result
}
