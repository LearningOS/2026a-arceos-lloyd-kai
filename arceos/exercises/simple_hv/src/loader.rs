use axhal::mem::PAGE_SIZE_4K;
use axhal::paging::MappingFlags;
use axmm::AddrSpace;
use std::fs::File;
use std::io::{self, Read};

use crate::VM_ENTRY;

pub fn load_vm_image(fname: &str, uspace: &mut AddrSpace) -> io::Result<()> {
    ax_println!("app: {}", fname);
    let mut file = File::open(fname)?;
    let mut buf = [0u8; PAGE_SIZE_4K];
    let mut size = 0;
    while size < buf.len() {
        let count = file.read(&mut buf[size..])?;
        if count == 0 {
            break;
        }
        size += count;
    }
    if size == 0 || (size == buf.len() && file.read(&mut [0u8; 1])? != 0) {
        return Err(io::Error::InvalidInput);
    }

    // 本练习的裸机程序只有一页。客体读取并执行该页即可，页表不授予写权限。
    uspace.map_alloc(
        VM_ENTRY.into(),
        PAGE_SIZE_4K,
        MappingFlags::READ | MappingFlags::EXECUTE | MappingFlags::USER,
        true,
    )?;
    // 内核通过直映初始化物理页。只复制文件实际读到的字节，余下空间保持页分配器的零值。
    uspace.write(VM_ENTRY.into(), &buf[..size])
}
