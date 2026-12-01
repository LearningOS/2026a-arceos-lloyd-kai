#![cfg_attr(feature = "axstd", no_std)]
#![cfg_attr(feature = "axstd", no_main)]
#![feature(asm_const)]
#![feature(riscv_ext_intrinsics)]

#[cfg(feature = "axstd")]
extern crate axstd as std;
extern crate alloc;
#[macro_use]
extern crate axlog;

mod task;
mod vcpu;
mod regs;
mod csrs;
mod sbi;
mod loader;

use alloc::boxed::Box;
use axmm::AddrSpace;
use vcpu::VmCpuRegisters;
use riscv::register::{scause, sstatus, stval};
use csrs::defs::hstatus;
use tock_registers::LocalRegisterCopy;
use csrs::{RiscvCsrTrait, CSR};
use vcpu::_run_guest;
use sbi::SbiMessage;
use loader::load_vm_image;
use axhal::mem::{phys_to_virt, virt_to_phys, PhysAddr};
use crate::regs::GprIndex::{self, A0, A1};

const VM_ENTRY: usize = 0x8020_0000;
const VIRTUAL_HART_ID: usize = 0x1234;
const VIRTUAL_DEVICE_ADDR: usize = 0x40;
const VIRTUAL_DEVICE_VALUE: usize = 0x6688;

// Sv39x4 在普通 Sv39 的顶层增加两位索引，根页表需要 2048 项和 16 KiB 对齐。
#[repr(C, align(16384))]
struct GuestRoot([u64; 2048]);

#[cfg_attr(feature = "axstd", no_mangle)]
fn main() {
    ax_println!("Hypervisor ...");

    // A new address space for vm.
    let mut uspace = axmm::new_user_aspace().unwrap();

    // Load vm binary file into address space.
    if let Err(e) = load_vm_image("/sbin/skernel2", &mut uspace) {
        panic!("Cannot load app! {:?}", e);
    }

    // Setup context to prepare to enter guest mode.
    let mut ctx = VmCpuRegisters::default();
    prepare_guest_context(&mut ctx);

    let mut guest_root = Box::new(GuestRoot([0; 2048]));
    let code_index = (VM_ENTRY >> 30) & 0x1ff;
    let source_root = phys_to_virt(uspace.page_table_root()).as_ptr().cast::<u64>();
    // 当前客体只装载一页代码。保留普通页表中指向该页的顶层项，其他顶层项继续为空。
    // uspace 持有后续的各级页表，在整个客体运行期间都有效。
    guest_root.0[code_index] = unsafe { source_root.add(code_index).read() };
    let guest_root_pa = virt_to_phys((guest_root.0.as_ptr() as usize).into());
    set_guest_translation(Some(guest_root_pa));

    while !run_guest(&mut ctx, &uspace) {}

    // 客体关机后先停止二阶段地址转换，失效缓存后页表才可以释放。
    set_guest_translation(None);
    drop(guest_root);
}

fn set_guest_translation(root: Option<PhysAddr>) {
    let hgatp = root.map_or(0, |root| {
        // MODE=8 选择 Sv39x4，低位字段保存物理页号而非字节地址。
        let address = usize::from(root);
        assert_eq!(address & (core::mem::align_of::<GuestRoot>() - 1), 0);
        (8usize << 60) | (address >> 12)
    });
    unsafe {
        core::arch::asm!(
            "csrw hgatp, {hgatp}",
            hgatp = in(reg) hgatp,
        );
        core::arch::riscv64::hfence_gvma_all();
    }
}

fn run_guest(ctx: &mut VmCpuRegisters, uspace: &AddrSpace) -> bool {
    unsafe {
        _run_guest(ctx);
    }

    vmexit_handler(ctx, uspace)
}

fn vmexit_handler(ctx: &mut VmCpuRegisters, uspace: &AddrSpace) -> bool {
    use scause::{Exception, Trap};

    let scause = scause::read();
    match scause.cause() {
        Trap::Exception(Exception::VirtualSupervisorEnvCall) => {
            let sbi_msg = SbiMessage::from_regs(ctx.guest_regs.gprs.a_regs()).ok();
            ax_println!("VmExit Reason: VSuperEcall: {:?}", sbi_msg);
            if let Some(msg) = sbi_msg {
                match msg {
                    SbiMessage::Reset(_) => {
                        let a0 = ctx.guest_regs.gprs.reg(A0);
                        let a1 = ctx.guest_regs.gprs.reg(A1);
                        ax_println!("a0 = {:#x}, a1 = {:#x}", a0, a1);
                        assert_eq!(a0, 0x6688);
                        assert_eq!(a1, 0x1234);
                        ax_println!("Shutdown vm normally!");
                        return true;
                    },
                    _ => todo!(),
                }
            } else {
                panic!("bad sbi message! ");
            }
        },
        Trap::Exception(reason @ (Exception::IllegalInstruction | Exception::LoadGuestPageFault)) => {
            let pc = ctx.guest_regs.sepc;
            let fault_value = stval::read();
            let mut bytes = [0; 4];
            // sepc 指向触发陷阱的客体指令。通过已验证的客体映射取指，不依赖 stval 提供指令位。
            uspace.read(pc.into(), &mut bytes).expect("Cannot read guest instruction");
            let instruction = u32::from_le_bytes(bytes);
            let operation = instruction & 0xffff_f07f; // 忽略 rd 所在的 11:7 位。
            let value = match reason {
                // CSRRS rd,mhartid,x0 是 csrr 的编码。HS 返回客体的虚拟 hart ID。
                Exception::IllegalInstruction if operation == 0xf140_2073 => VIRTUAL_HART_ID,
                // 未映射的 0x40 作为本练习的虚拟设备地址，仿真 ld rd,64(x0) 的结果。
                Exception::LoadGuestPageFault
                    if operation == 0x0400_3003 && fault_value == VIRTUAL_DEVICE_ADDR =>
                {
                    VIRTUAL_DEVICE_VALUE
                }
                _ => panic!(
                    "Unexpected guest trap {:?}, instruction {:#010x}, sepc {:#x}, stval {:#x}",
                    reason, instruction, pc, fault_value
                ),
            };

            let destination = GprIndex::from_raw((instruction >> 7) & 0x1f).unwrap();
            ctx.guest_regs.gprs.set_reg(destination, value);
            // 这两条指令都是 32 位。仿真后推进 PC，否则重入时会重复触发相同陷阱。
            ctx.guest_regs.sepc += 4;
        },
        _ => {
            panic!(
                "Unhandled trap: {:?}, sepc: {:#x}, stval: {:#x}",
                scause.cause(),
                ctx.guest_regs.sepc,
                stval::read()
            );
        }
    }
    false
}

fn prepare_guest_context(ctx: &mut VmCpuRegisters) {
    // Set hstatus
    let mut hstatus = LocalRegisterCopy::<usize, hstatus::Register>::new(
        riscv::register::hstatus::read().bits(),
    );
    // Set Guest bit in order to return to guest mode.
    hstatus.modify(hstatus::spv::Guest);
    // Set SPVP bit in order to accessing VS-mode memory from HS-mode.
    hstatus.modify(hstatus::spvp::Supervisor);
    CSR.hstatus.write_value(hstatus.get());
    ctx.guest_regs.hstatus = hstatus.get();

    // Set sstatus in guest mode.
    let mut sstatus = sstatus::read();
    sstatus.set_spp(sstatus::SPP::Supervisor);
    ctx.guest_regs.sstatus = sstatus.bits();
    // Return to entry to start vm.
    ctx.guest_regs.sepc = VM_ENTRY;
}
