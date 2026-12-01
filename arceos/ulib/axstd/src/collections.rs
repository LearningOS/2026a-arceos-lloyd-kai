//! 在保留 alloc 集合的同时提供适用于裸机环境的哈希表。

pub use alloc::collections::*;

use alloc::vec::Vec;
use core::borrow::Borrow;
use core::hash::{Hash, Hasher};
use core::mem;

/// 用哈希定位桶，再用键的相等判断处理碰撞的映射。
pub struct HashMap<K, V> {
    buckets: Vec<Vec<(K, V)>>,
    len: usize,
}

impl<K, V> HashMap<K, V> {
    /// 创建空映射。第一次插入时才分配内存，空表不占用堆。
    pub const fn new() -> Self {
        Self {
            buckets: Vec::new(),
            len: 0,
        }
    }

    /// 返回已有键值对的数量。
    pub fn len(&self) -> usize {
        self.len
    }

    /// 检查表是否为空。
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 遍历表中的键值对。桶会在扩容时重新排列，因此遍历没有固定顺序。
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.buckets.iter().flatten().map(|(key, value)| (key, value))
    }
}

impl<K, V> Default for HashMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Eq + Hash, V> HashMap<K, V> {
    /// 返回键对应的值。
    pub fn get<Q: ?Sized + Eq + Hash>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        if self.is_empty() {
            return None;
        }

        self.buckets[bucket_index(key_hash(key), self.buckets.len())]
            .iter()
            .find_map(|(stored, value)| (stored.borrow() == key).then_some(value))
    }

    /// 保存键值对，并返回该键原有的值（若存在）。
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let hash = key_hash(&key);
        if !self.is_empty() {
            let index = bucket_index(hash, self.buckets.len());
            let bucket = &mut self.buckets[index];
            if let Some((_, stored)) = bucket.iter_mut().find(|(stored, _)| stored == &key) {
                // 哈希相同的不同键可以共存。相等的键才替换值，且不增加计数。
                return Some(mem::replace(stored, value));
            }
        }

        if self.len == self.buckets.len() {
            // 将平均桶长限制在 1 附近。扩容后掩码变化，旧键必须重新配桶。
            let mut buckets = Vec::new();
            buckets.resize_with(self.buckets.len().max(4) * 2, Vec::new);
            let bucket_count = buckets.len();
            for (key, value) in self.buckets.drain(..).flatten() {
                buckets[bucket_index(key_hash(&key), bucket_count)].push((key, value));
            }
            self.buckets = buckets;
        }

        let index = bucket_index(hash, self.buckets.len());
        self.buckets[index].push((key, value));
        self.len += 1;
        None
    }
}

fn bucket_index(hash: u64, bucket_count: usize) -> usize {
    // 桶数从 8 开始翻倍，用低位掩码代替除法。
    hash as usize & (bucket_count - 1)
}

#[allow(deprecated)]
fn key_hash<Q: ?Sized + Hash>(key: &Q) -> u64 {
    // 这个裸机课程环境没有 std::hash::DefaultHasher 或操作系统随机源。
    // 使用 core 自带的固定种子 SipHasher 为课程应用的键分桶，无需新增依赖。
    let mut hasher = core::hash::SipHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}
