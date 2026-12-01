#![no_std]

use allocator::{AllocError, AllocResult, BaseAllocator, ByteAllocator, PageAllocator};
use core::alloc::Layout;
use core::ptr::NonNull;

/// 供正式分配器启动前使用的双端内存分配器。
///
/// 字节从低地址向上分配，页从高地址向下分配。两个游标之间是空闲区间，
/// 所有活跃的字节分配归还后才一起收回低端空间。高端已经分配的页保持有效。
pub struct EarlyAllocator<const SIZE: usize> {
    start: usize,
    end: usize,
    byte_next: usize,
    page_next: usize,
    live_byte_allocations: usize,
}

impl<const SIZE: usize> EarlyAllocator<SIZE> {
    pub const fn new() -> Self {
        assert!(SIZE.is_power_of_two());
        Self {
            start: 0,
            end: 0,
            byte_next: 0,
            page_next: 0,
            live_byte_allocations: 0,
        }
    }

    fn full_pages(start: usize, end: usize) -> usize {
        // 向上取整起点、向下取整终点。两端不足一页的字节都不能当成完整页。
        let first_page = start / SIZE + usize::from(start % SIZE != 0);
        (end / SIZE).saturating_sub(first_page)
    }
}

impl<const SIZE: usize> BaseAllocator for EarlyAllocator<SIZE> {
    fn init(&mut self, start: usize, size: usize) {
        let end = start.checked_add(size).expect("allocator address range overflow");
        self.start = start;
        self.end = end;
        self.byte_next = start;
        self.page_next = end;
        self.live_byte_allocations = 0;
    }

    fn add_memory(&mut self, start: usize, size: usize) -> AllocResult {
        let end = start.checked_add(size).ok_or(AllocError::InvalidParam)?;
        if size == 0 {
            return Err(AllocError::InvalidParam);
        }

        if self.start == self.end {
            self.init(start, size);
        } else if start < self.end && end > self.start {
            return Err(AllocError::MemoryOverlap);
        } else if end == self.start {
            // 低端扩展可直接接入。已有字节分配时，待它们全部归还再使用新的起点。
            self.start = start;
            if self.live_byte_allocations == 0 {
                self.byte_next = start;
            }
        } else if start == self.end && self.page_next == self.end {
            // 高端只有在没有活动页时才能延长，否则把页游标上移会使旧页被重复分配。
            self.end = end;
            self.page_next = end;
        } else {
            return Err(AllocError::InvalidParam);
        }

        Ok(())
    }
}

impl<const SIZE: usize> ByteAllocator for EarlyAllocator<SIZE> {
    fn alloc(&mut self, layout: Layout) -> AllocResult<NonNull<u8>> {
        if layout.size() == 0 {
            // 零长度调用只需要一个对齐的非空地址，不占用实际空间。
            return NonNull::new(layout.align() as *mut u8).ok_or(AllocError::InvalidParam);
        }

        // 先把起点向上对齐，此处也避开零地址，因为调用者需要 NonNull 指针。
        let mask = layout.align() - 1;
        let start = self.byte_next.max(1).checked_add(mask).ok_or(AllocError::NoMemory)? & !mask;
        let end = start.checked_add(layout.size()).ok_or(AllocError::NoMemory)?;
        if end > self.page_next {
            return Err(AllocError::NoMemory);
        }
        let ptr = NonNull::new(start as *mut u8).ok_or(AllocError::NoMemory)?;
        let live = self.live_byte_allocations.checked_add(1).ok_or(AllocError::NoMemory)?;

        // 所有检查都通过后再移动游标，失败的分配不能消耗内存。
        self.byte_next = end;
        self.live_byte_allocations = live;
        Ok(ptr)
    }

    fn dealloc(&mut self, pos: NonNull<u8>, layout: Layout) {
        if layout.size() == 0 {
            return;
        }

        let start = pos.as_ptr() as usize;
        debug_assert!(start >= self.start && start.checked_add(layout.size()).is_some_and(|end| end <= self.byte_next));
        self.live_byte_allocations = self.live_byte_allocations.checked_sub(1)
            .expect("allocator deallocation without a live allocation");
        if self.live_byte_allocations == 0 {
            // 只回收最后一个字节分配归还后的整段空间，因为中间没有逐块保存空闲区。
            self.byte_next = self.start;
        }
    }

    fn total_bytes(&self) -> usize {
        self.end - self.start
    }

    fn used_bytes(&self) -> usize {
        self.byte_next - self.start
    }

    fn available_bytes(&self) -> usize {
        self.page_next - self.byte_next
    }
}

impl<const SIZE: usize> PageAllocator for EarlyAllocator<SIZE> {
    const PAGE_SIZE: usize = SIZE;

    fn alloc_pages(&mut self, num_pages: usize, align_pow2: usize) -> AllocResult<usize> {
        if num_pages == 0 || !align_pow2.is_power_of_two() {
            return Err(AllocError::InvalidParam);
        }

        let bytes = num_pages.checked_mul(SIZE).ok_or(AllocError::NoMemory)?;
        let align = align_pow2.max(SIZE);
        // 从高端减去整段后向下对齐，保证起点满足页对齐，也满足调用者请求的更大对齐。
        let start = self.page_next.checked_sub(bytes).ok_or(AllocError::NoMemory)? & !(align - 1);
        if start < self.byte_next {
            return Err(AllocError::NoMemory);
        }

        self.page_next = start;
        Ok(start)
    }

    fn dealloc_pages(&mut self, _pos: usize, _num_pages: usize) {
        // 引导期页按生命周期保留。没有逐页记录，任意上移游标都可能覆盖仍在用的页表。
    }

    fn total_pages(&self) -> usize {
        Self::full_pages(self.start, self.end)
    }

    fn used_pages(&self) -> usize {
        Self::full_pages(self.page_next, self.end)
    }

    fn available_pages(&self) -> usize {
        Self::full_pages(self.byte_next, self.page_next)
    }
}
