//! `LibcOs`'s VFIO and IOMMUFD maps beyond the IOAS map: a type 1 container's DMA map, an IOMMUFD
//! map of a file, a VFIO device's region as a dma-buf, and the typed requests of a VFIO device and a
//! DFL FPGA.

/// Expands to `LibcOs`'s VFIO calls, as items of its `Os` implementation.
macro_rules! vfio_impl {
    () => {
        #[inline]
        #[track_caller]
        unsafe fn vfio_map_dma(&self, container: &impl AsDescriptor<Self>, map: &LibcMapping<K>, range: Range<usize>, iova: u64, flags: VfioDmaFlags) -> io::Result<()> {
            typed!(self, VfioMapDma, ("{} {map:?} {range:?} {iova:#x} {flags:?}", container.as_descriptor()), {
                let (p, n) = run_of(map, &range)?;
                let fd = container.as_descriptor().fd()?;
                // SAFETY: `container` is a VFIO container, and the device's access to the range is
                // the caller's to keep apart from Rust references (this fn's `# Safety`); the range
                // is inside `map`'s run (checked by `run_of`), memory the caller owns.
                unsafe { self.kernel.vfio_map_dma(fd, p.addr().get(), n as u64, iova, flags) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn vfio_unmap_dma(&self, container: &impl AsDescriptor<Self>, iova: u64, size: u64) -> io::Result<u64> {
            typed!(self, VfioUnmapDma, ("{} {iova:#x} {size:#x}", container.as_descriptor()), {
                let fd = container.as_descriptor().fd()?;
                // SAFETY: `container` is a VFIO container (this fn's `# Safety`).
                unsafe { self.kernel.vfio_unmap_dma(fd, iova, size) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn iommufd_map_file(&self, iommufd: &impl AsDescriptor<Self>, ioas_id: u32, file: &impl AsDescriptor<Self>, range: Range<u64>, iova: u64, flags: IoasMapFlags) -> io::Result<u64> {
            typed!(
                self,
                IommufdMapFile,
                ("{} {ioas_id} {} {range:?} {iova:#x} {flags:?}", iommufd.as_descriptor(), file.as_descriptor()),
                {
                    let length = range.end.checked_sub(range.start).ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
                    let (fd, file) = (iommufd.as_descriptor().fd()?, file.as_descriptor().fd()?);
                    // SAFETY: `iommufd` is a `/dev/iommu` descriptor, and the device's access to the
                    // file's pages is the caller's to keep apart from Rust references (this fn's
                    // `# Safety`).
                    unsafe { self.kernel.iommufd_map_file(fd, ioas_id, file, range.start, length, iova, flags) }
                }
            )
        }
        #[track_caller]
        unsafe fn vfio_device_dma_buf(&self, device: &impl AsDescriptor<Self>, region: u32, ranges: &[Range<u64>]) -> io::Result<DmaBuf<LibcFd<K>>> {
            typed!(self, VfioDeviceDmaBuf, ("{} {region} {ranges:?}", device.as_descriptor()), {
                if ranges.is_empty() {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "a dma-buf of no ranges"));
                }
                let size = ranges.iter().try_fold(0u64, |n, r| r.end.checked_sub(r.start).and_then(|len| n.checked_add(len)));
                let size = size.and_then(|n| usize::try_from(n).ok()).ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
                let fd = device.as_descriptor().fd()?;
                // SAFETY: `device` is a VFIO device descriptor (this fn's `# Safety`).
                let buf = unsafe { self.kernel.vfio_device_dma_buf(fd, region, ranges) }?;
                Ok(DmaBuf::from_exported(self.fd(buf), size))
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn iommufd_ioas_alloc(&self, iommufd: &impl AsDescriptor<Self>) -> io::Result<u32> {
            typed!(self, IommufdIoasAlloc, ("{}", iommufd.as_descriptor()), {
                let iommufd = iommufd.as_descriptor().fd()?;
                // SAFETY: `iommufd` is a `/dev/iommu` descriptor (this fn's `# Safety`).
                unsafe { self.kernel.iommufd_ioas_alloc(iommufd) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn vfio_bind_iommufd(&self, device: &impl AsDescriptor<Self>, iommufd: &impl AsDescriptor<Self>) -> io::Result<u32> {
            typed!(self, VfioBindIommufd, ("{} {}", device.as_descriptor(), iommufd.as_descriptor()), {
                let device = device.as_descriptor().fd()?;
                let iommufd = iommufd.as_descriptor().fd()?;
                // SAFETY: `device` is a VFIO device descriptor and `iommufd` a `/dev/iommu` one (this fn's `# Safety`).
                unsafe { self.kernel.vfio_bind_iommufd(device, iommufd) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn vfio_attach_iommufd(&self, device: &impl AsDescriptor<Self>, pt_id: u32) -> io::Result<u32> {
            typed!(self, VfioAttachIommufd, ("{} {pt_id}", device.as_descriptor()), {
                let device = device.as_descriptor().fd()?;
                // SAFETY: `device` is a VFIO device descriptor (this fn's `# Safety`).
                unsafe { self.kernel.vfio_attach_iommufd(device, pt_id) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn vfio_device_info(&self, device: &impl AsDescriptor<Self>) -> io::Result<VfioDeviceInfo> {
            typed!(self, VfioDeviceInfo, ("{}", device.as_descriptor()), {
                let device = device.as_descriptor().fd()?;
                // SAFETY: `device` is a VFIO device descriptor (this fn's `# Safety`).
                unsafe { self.kernel.vfio_device_info(device) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn vfio_region_info(&self, device: &impl AsDescriptor<Self>, region: u32) -> io::Result<DeviceRegion> {
            typed!(self, VfioRegionInfo, ("{} {region}", device.as_descriptor()), {
                let device = device.as_descriptor().fd()?;
                // SAFETY: `device` is a VFIO device descriptor (this fn's `# Safety`).
                unsafe { self.kernel.vfio_region_info(device, region) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn vfio_irq_info(&self, device: &impl AsDescriptor<Self>, index: u32) -> io::Result<VfioIrqInfo> {
            typed!(self, VfioIrqInfo, ("{} {index}", device.as_descriptor()), {
                let device = device.as_descriptor().fd()?;
                // SAFETY: `device` is a VFIO device descriptor (this fn's `# Safety`).
                unsafe { self.kernel.vfio_irq_info(device, index) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn vfio_set_irqs(&self, device: &impl AsDescriptor<Self>, index: u32, start: u32, eventfds: &[Option<&LibcFd<K>>]) -> io::Result<()> {
            typed!(self, VfioSetIrqs, ("{} {index} {start} {} eventfds", device.as_descriptor(), eventfds.len()), {
                let device = device.as_descriptor().fd()?;
                let eventfds = lent(eventfds);
                // SAFETY: `device` is a VFIO device descriptor (this fn's `# Safety`).
                unsafe { self.kernel.vfio_set_irqs(device, index, start, &eventfds) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn vfio_unmask_irqs(&self, device: &impl AsDescriptor<Self>, index: u32, start: u32, count: u32) -> io::Result<()> {
            typed!(self, VfioUnmaskIrqs, ("{} {index} {start} {count}", device.as_descriptor()), {
                let device = device.as_descriptor().fd()?;
                // SAFETY: `device` is a VFIO device descriptor (this fn's `# Safety`).
                unsafe { self.kernel.vfio_unmask_irqs(device, index, start, count) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn vfio_device_reset(&self, device: &impl AsDescriptor<Self>) -> io::Result<()> {
            typed!(self, VfioDeviceReset, ("{}", device.as_descriptor()), {
                let device = device.as_descriptor().fd()?;
                // SAFETY: `device` is a VFIO device descriptor (this fn's `# Safety`).
                unsafe { self.kernel.vfio_device_reset(device) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn dfl_port_info(&self, port: &impl AsDescriptor<Self>) -> io::Result<DflPortInfo> {
            typed!(self, DflPortInfo, ("{}", port.as_descriptor()), {
                let port = port.as_descriptor().fd()?;
                // SAFETY: `port` is a DFL port descriptor (this fn's `# Safety`).
                unsafe { self.kernel.dfl_port_info(port) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn dfl_port_region_info(&self, port: &impl AsDescriptor<Self>, region: u32) -> io::Result<DeviceRegion> {
            typed!(self, DflPortRegionInfo, ("{} {region}", port.as_descriptor()), {
                let port = port.as_descriptor().fd()?;
                // SAFETY: `port` is a DFL port descriptor (this fn's `# Safety`).
                unsafe { self.kernel.dfl_port_region_info(port, region) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn dfl_port_reset(&self, port: &impl AsDescriptor<Self>) -> io::Result<()> {
            typed!(self, DflPortReset, ("{}", port.as_descriptor()), {
                let port = port.as_descriptor().fd()?;
                // SAFETY: `port` is a DFL port descriptor (this fn's `# Safety`).
                unsafe { self.kernel.dfl_port_reset(port) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn dfl_port_set_irqs(&self, port: &impl AsDescriptor<Self>, irq: DflIrq, start: u32, eventfds: &[Option<&LibcFd<K>>]) -> io::Result<()> {
            typed!(self, DflPortSetIrqs, ("{} {irq:?} {start} {} eventfds", port.as_descriptor(), eventfds.len()), {
                let port = port.as_descriptor().fd()?;
                let eventfds = lent(eventfds);
                // SAFETY: `port` is a DFL port descriptor (this fn's `# Safety`).
                unsafe { self.kernel.dfl_port_set_irqs(port, irq, start, &eventfds) }
            })
        }
        #[inline]
        #[track_caller]
        unsafe fn dfl_fme_port_pr(&self, fme: &impl AsDescriptor<Self>, port_id: u32, image: &[u8]) -> io::Result<()> {
            typed!(self, DflFmePortPr, ("{} {port_id} {} bytes", fme.as_descriptor(), image.len()), {
                let fme = fme.as_descriptor().fd()?;
                // SAFETY: `fme` is a DFL management engine descriptor (this fn's `# Safety`).
                unsafe { self.kernel.dfl_fme_port_pr(fme, port_id, image) }
            })
        }
    };
}

pub(super) use vfio_impl;
