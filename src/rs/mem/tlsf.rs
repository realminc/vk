//! Integer TLSF placement metadata; no Vulkan resources or native calls.
//!
//! Donor: VMA 3.4.0, 3aa921224c154a0d2c43912bc88e1c42ce1f7607,
//! `VmaBlockMetadata_TLSF::{CreateAllocationRequest,Alloc,Free,SizeToMemoryClass,
//! SizeToSecondIndex,FindFreeBlock,CheckBlock}`. See licenses/vma/MIT.txt.
//! Adaptation: stable arena indices, checked arithmetic/generations, fallible
//! reservation before mutation and a 64-bit first-level map for the full u64 domain.
//! Bucket geometry follows donor virtual mode. Native resource blocks
//! reuse it with atom isolation and physical-neighbor granularity checks.

use super::{
	AllocError,
	granularity::{Granularity, ResourceClass},
	host::{HostMemory, HostVec},
	virtual_block::{PlacementStrategy, VirtualAllocationInfo, VirtualBlockStats},
};

use std::num::NonZeroU64;

const NONE: u32 = u32::MAX;
const CLASSES: usize = 57;

#[derive(Clone, Copy, PartialEq)]
enum State {
	Unused,
	Taken,
	Free,
}

// 48-byte node layout: compact u32 physical links eliminate 56-byte imul
// indexing while keeping previous_free/next_free in dedicated integer fields
// without read-modify-write bit packing.
struct Node {
	offset: u64,
	size: u64,
	// Taken: generation serial and consumer metadata. Free: previous/next
	// free-list indices. Unused: next recycled index. These lifetimes never overlap.
	// Donor: VMA TLSF Block's free-link/user-data union; integer storage keeps
	// the Rust adaptation safe without pointer punning or narrowed generations.
	serial: u64,
	user_data: usize,
	previous: u32,
	next: u32,
	state: State,
	class: ResourceClass,
}

impl Node {
	#[inline(always)]
	fn new(offset: u64, size: u64, previous: u32, next: u32) -> Self {
		Self {
			offset,
			size,
			serial: 0,
			user_data: 0,
			previous,
			next,
			state: State::Taken,
			class: ResourceClass::Unassigned,
		}
	}

	#[inline(always)]
	fn previous_free(&self) -> u32 {
		debug_assert!(self.state == State::Free);
		self.serial as u32
	}

	#[inline(always)]
	fn set_previous_free(&mut self, index: u32) {
		debug_assert!(self.state == State::Free);
		self.serial = u64::from(index);
	}

	#[inline(always)]
	fn next_free(&self) -> u32 {
		debug_assert!(self.state != State::Taken);
		self.user_data as u32
	}

	#[inline(always)]
	fn set_next_free(&mut self, index: u32) {
		debug_assert!(self.state != State::Taken);
		self.user_data = index as usize;
	}
}

// Placement can fail in only these four ways. Keep its private return value
// compact; expanding the public allocator error inside the inner loop forces
// large Result copies even on success. Public error variants stay identical.
#[derive(Clone, Copy)]
enum PlacementError {
	InvalidRequest,
	SerialExhausted,
	OutOfSpace,
	HostAllocationFailed,
}

impl From<PlacementError> for AllocError {
	fn from(error: PlacementError) -> Self {
		match error {
			PlacementError::InvalidRequest => {
				Self::InvalidRequest("size must be nonzero and alignment a power of two")
			}
			PlacementError::SerialExhausted => Self::SerialExhausted,
			PlacementError::OutOfSpace => Self::OutOfSpace,
			PlacementError::HostAllocationFailed => Self::HostAllocationFailed,
		}
	}
}

pub(super) struct Tlsf<'callbacks> {
	pub(super) granularity: Granularity,
	size: u64,
	nodes: HostVec<'callbacks, Node>,
	head: u32,
	tail: u32,
	recycled: u32,
	recycled_count: usize,
	heads: HostVec<'callbacks, u32>,
	first_map: u64,
	second_maps: [u32; CLASSES],
	free_count: usize,
	free_bytes: u64,
	allocations: usize,
	linear_count: usize,
	optimal_count: usize,
	unknown_count: usize,
	next_serial: u64,
	// Reason for the most recent failed placement; meaningful only immediately
	// after `place_resource` returns None. Never part of placement state.
	failure: PlacementError,
}

#[inline(always)]
fn class(size: u64) -> (usize, usize) {
	debug_assert!(size != 0);
	if size <= 256 {
		(0, ((size - 1) / 8) as usize)
	} else {
		let first = (63 - size.leading_zeros()) as usize - 7;
		(first, ((size >> (first + 2)) ^ 32) as usize)
	}
}

#[inline(always)]
fn list(size: u64) -> usize {
	let (first, second) = class(size);
	first * 32 + second
}

#[inline(always)]
fn next_size(size: u64) -> Option<u64> {
	if size > 256 {
		size.checked_add(1 << (63 - size.leading_zeros() - 5))
	} else if size > 248 {
		Some(257)
	} else {
		Some(size + 8)
	}
}

#[inline(always)]
fn fits_simple_node(node: &Node, size: u64, align_mask: u64) -> (bool, u64) {
	if node.size < size {
		return (false, 0);
	}
	let Some(aligned) = node.offset.checked_add(align_mask) else {
		return (false, 0);
	};
	let offset = aligned & !align_mask;
	(offset - node.offset <= node.size - size, offset)
}

impl<'callbacks> Tlsf<'callbacks> {
	#[inline(always)]
	pub(super) fn is_empty(&self) -> bool {
		self.allocations == 0
	}

	pub(super) fn new(size: u64) -> Result<Self, AllocError> {
		Self::new_with_host(size, HostMemory::default())
	}

	pub(super) fn host_memory(&self) -> HostMemory<'callbacks> {
		self.nodes.host_memory()
	}

	pub(super) fn new_with_host(size: u64, host: HostMemory<'callbacks>) -> Result<Self, AllocError> {
		if size == 0 {
			return Err(AllocError::InvalidRequest(
				"virtual block size must be nonzero",
			));
		}
		let mut heads = HostVec::new(host);
		heads
			.try_reserve_exact(list(size) + 1)
			.map_err(|_| AllocError::HostAllocationFailed)?;
		heads.resize_reserved(list(size) + 1, NONE);
		let mut nodes = HostVec::new(host);
		nodes
			.try_reserve_exact(1)
			.map_err(|_| AllocError::HostAllocationFailed)?;
		let mut tail = Node::new(0, size, NONE, NONE);
		tail.state = State::Free;
		nodes.push_reserved(tail);
		Ok(Self {
			granularity: Granularity(Some(1)),
			size,
			nodes,
			head: 0,
			tail: 0,
			recycled: NONE,
			recycled_count: 0,
			heads,
			first_map: 0,
			second_maps: [0; CLASSES],
			free_count: 0,
			free_bytes: 0,
			allocations: 0,
			linear_count: 0,
			optimal_count: 0,
			unknown_count: 0,
			next_serial: 1,
			failure: PlacementError::OutOfSpace,
		})
	}

	#[inline(always)]
	fn needs_granularity(&self, class: ResourceClass) -> bool {
		if self.granularity.0 == Some(1) {
			return false;
		}
		match class {
			ResourceClass::Unassigned => false,
			ResourceClass::Buffer | ResourceClass::LinearImage => {
				self.optimal_count != 0 || self.unknown_count != 0
			}
			ResourceClass::OptimalImage => self.linear_count != 0 || self.unknown_count != 0,
			ResourceClass::UnknownImage | ResourceClass::Unknown => self.allocations != 0,
		}
	}

	#[cold]
	#[inline(never)]
	fn add_class_count(&mut self, class: ResourceClass) {
		match class {
			ResourceClass::Unassigned => {}
			ResourceClass::Buffer | ResourceClass::LinearImage => self.linear_count += 1,
			ResourceClass::OptimalImage => self.optimal_count += 1,
			ResourceClass::UnknownImage | ResourceClass::Unknown => self.unknown_count += 1,
		}
	}

	#[cold]
	#[inline(never)]
	fn sub_class_count(&mut self, class: ResourceClass) {
		match class {
			ResourceClass::Unassigned => {}
			ResourceClass::Buffer | ResourceClass::LinearImage => self.linear_count -= 1,
			ResourceClass::OptimalImage => self.optimal_count -= 1,
			ResourceClass::UnknownImage | ResourceClass::Unknown => self.unknown_count -= 1,
		}
	}

	#[inline(always)]
	fn find_free(&self, size: u64) -> (u32, usize) {
		let (mut first, second) = class(size);
		let mut inner = self.second_maps[first] & (u32::MAX << second);
		if inner == 0 {
			let higher = self.first_map & (u64::MAX << (first + 1));
			if higher == 0 {
				return (NONE, 0);
			}
			first = higher.trailing_zeros() as usize;
			inner = self.second_maps[first];
		}
		let index = first * 32 + inner.trailing_zeros() as usize;
		(self.heads[index], index)
	}

	#[inline]
	fn find_next_bucket(&self, start: usize) -> (u32, usize) {
		if start >= self.heads.len() {
			return (NONE, 0);
		}
		let mut first = start >> 5;
		let second = start & 31;
		let mut inner = self.second_maps[first] & (u32::MAX << second);
		if inner == 0 {
			if first + 1 >= CLASSES {
				return (NONE, 0);
			}
			let higher = self.first_map & (u64::MAX << (first + 1));
			if higher == 0 {
				return (NONE, 0);
			}
			first = higher.trailing_zeros() as usize;
			inner = self.second_maps[first];
		}
		let index = first * 32 + inner.trailing_zeros() as usize;
		(self.heads[index], index)
	}

	#[inline(always)]
	fn fits_simple_index(&self, index: u32, size: u64, align_mask: u64) -> (u32, u64) {
		let (ok, offset) = fits_simple_node(&self.nodes[index as usize], size, align_mask);
		if ok { (index, offset) } else { (NONE, 0) }
	}

	#[inline]
	fn search_list_simple(&self, mut index: u32, size: u64, align_mask: u64) -> (u32, u64) {
		let nodes: &[_] = &self.nodes;
		while index != NONE {
			let current = &nodes[index as usize];
			let (ok, offset) = fits_simple_node(current, size, align_mask);
			if ok {
				return (index, offset);
			}
			index = current.next_free();
		}
		(NONE, 0)
	}

	#[inline(never)]
	fn choose_min_offset_simple(&self, size: u64, align_mask: u64) -> (u32, u64) {
		// Donor walks backwards then materializes ascending candidates. Walking
		// the same physical sequence forwards preserves order without a temporary Vec.
		let nodes: &[_] = &self.nodes;
		let tail = self.tail;
		let mut index = self.head;
		while index != tail {
			let current = &nodes[index as usize];
			if current.state == State::Free {
				let (ok, offset) = fits_simple_node(current, size, align_mask);
				if ok {
					return (index, offset);
				}
			}
			index = current.next;
		}
		self.fits_simple_index(tail, size, align_mask)
	}

	#[cold]
	#[inline(never)]
	fn choose_fallback_simple(&self, next: (u32, usize), size: u64, align_mask: u64) -> (u32, u64) {
		if next.0 == NONE {
			return (NONE, 0);
		}
		let mut start = next.1 + 1;
		loop {
			let (head, bucket) = self.find_next_bucket(start);
			if head == NONE {
				return (NONE, 0);
			}
			let hit = self.search_list_simple(head, size, align_mask);
			if hit.0 != NONE {
				return hit;
			}
			start = bucket + 1;
		}
	}

	#[inline]
	fn choose_simple(&self, size: u64, align_mask: u64, strategy: PlacementStrategy) -> (u32, u64) {
		if self.free_count == 0 {
			return self.fits_simple_index(self.tail, size, align_mask);
		}
		match strategy {
			PlacementStrategy::MinMemory => {
				let (prev_head, _) = self.find_free(size);
				if prev_head != NONE {
					let hit = self.search_list_simple(prev_head, size, align_mask);
					if hit.0 != NONE {
						return hit;
					}
				}
				let tail_hit = self.fits_simple_index(self.tail, size, align_mask);
				if tail_hit.0 != NONE {
					return tail_hit;
				}
				let next = match next_size(size) {
					Some(next_sz) => self.find_free(next_sz),
					None => (NONE, 0),
				};
				if next.0 != NONE {
					let hit = self.search_list_simple(next.0, size, align_mask);
					if hit.0 != NONE {
						return hit;
					}
				}
				self.choose_fallback_simple(next, size, align_mask)
			}
			PlacementStrategy::Default => {
				let next = match next_size(size) {
					Some(next_sz) => self.find_free(next_sz),
					None => (NONE, 0),
				};
				if next.0 != NONE {
					let hit = self.search_list_simple(next.0, size, align_mask);
					if hit.0 != NONE {
						return hit;
					}
				}
				let tail_hit = self.fits_simple_index(self.tail, size, align_mask);
				if tail_hit.0 != NONE {
					return tail_hit;
				}
				let (prev_head, _) = self.find_free(size);
				if prev_head != NONE {
					let hit = self.search_list_simple(prev_head, size, align_mask);
					if hit.0 != NONE {
						return hit;
					}
				}
				self.choose_fallback_simple(next, size, align_mask)
			}
			PlacementStrategy::MinTime => {
				let next = match next_size(size) {
					Some(next_sz) => self.find_free(next_sz),
					None => (NONE, 0),
				};
				if next.0 != NONE {
					let hit = self.fits_simple_index(next.0, size, align_mask);
					if hit.0 != NONE {
						return hit;
					}
				}
				let tail_hit = self.fits_simple_index(self.tail, size, align_mask);
				if tail_hit.0 != NONE {
					return tail_hit;
				}
				if next.0 != NONE {
					let rest = self.nodes[next.0 as usize].next_free();
					let hit = self.search_list_simple(rest, size, align_mask);
					if hit.0 != NONE {
						return hit;
					}
				}
				let (prev_head, _) = self.find_free(size);
				if prev_head != NONE {
					let hit = self.search_list_simple(prev_head, size, align_mask);
					if hit.0 != NONE {
						return hit;
					}
				}
				self.choose_fallback_simple(next, size, align_mask)
			}
			PlacementStrategy::MinOffset => self.choose_min_offset_simple(size, align_mask),
		}
	}

	fn fits_granularity(
		&self,
		index: u32,
		size: u64,
		align_mask: u64,
		class: ResourceClass,
	) -> (u32, u64) {
		let node = &self.nodes[index as usize];
		let end = node.offset + node.size;
		let Some(aligned) = node.offset.checked_add(align_mask) else {
			return (NONE, 0);
		};
		let mut offset = aligned & !align_mask;
		if offset > end || size > end - offset {
			return (NONE, 0);
		}
		if node.previous != NONE {
			let previous = &self.nodes[node.previous as usize];
			debug_assert!(previous.state == State::Taken);
			let Some(after) = self.granularity.after(
				offset,
				class,
				previous.offset,
				previous.size,
				previous.class,
			) else {
				return (NONE, 0);
			};
			offset = after;
		}
		if offset > end || size > end - offset {
			return (NONE, 0);
		}
		if node.next != NONE {
			let next = &self.nodes[node.next as usize];
			debug_assert!(next.state == State::Taken);
			if self
				.granularity
				.conflict(offset, size, class, next.offset, next.class)
			{
				return (NONE, 0);
			}
		}
		(index, offset)
	}

	fn search_list_granularity(
		&self,
		mut index: u32,
		size: u64,
		align_mask: u64,
		class: ResourceClass,
	) -> (u32, u64) {
		while index != NONE {
			let hit = self.fits_granularity(index, size, align_mask, class);
			if hit.0 != NONE {
				return hit;
			}
			index = self.nodes[index as usize].next_free();
		}
		(NONE, 0)
	}

	#[cold]
	#[inline(never)]
	fn choose_granularity(
		&self,
		size: u64,
		align_mask: u64,
		strategy: PlacementStrategy,
		class: ResourceClass,
	) -> (u32, u64) {
		if self.free_count == 0 {
			return self.fits_granularity(self.tail, size, align_mask, class);
		}
		if strategy == PlacementStrategy::MinOffset {
			let mut index = self.head;
			while index != self.tail {
				let current = &self.nodes[index as usize];
				if current.state == State::Free {
					let hit = self.fits_granularity(index, size, align_mask, class);
					if hit.0 != NONE {
						return hit;
					}
				}
				index = current.next;
			}
			return self.fits_granularity(self.tail, size, align_mask, class);
		}
		let next = match next_size(size) {
			Some(next_sz) => self.find_free(next_sz),
			None => (NONE, 0),
		};
		match strategy {
			PlacementStrategy::MinMemory => {
				let (prev_head, _) = self.find_free(size);
				let hit = self.search_list_granularity(prev_head, size, align_mask, class);
				if hit.0 != NONE {
					return hit;
				}
				let tail_hit = self.fits_granularity(self.tail, size, align_mask, class);
				if tail_hit.0 != NONE {
					return tail_hit;
				}
				let hit = self.search_list_granularity(next.0, size, align_mask, class);
				if hit.0 != NONE {
					return hit;
				}
			}
			PlacementStrategy::Default => {
				let hit = self.search_list_granularity(next.0, size, align_mask, class);
				if hit.0 != NONE {
					return hit;
				}
				let tail_hit = self.fits_granularity(self.tail, size, align_mask, class);
				if tail_hit.0 != NONE {
					return tail_hit;
				}
				let (prev_head, _) = self.find_free(size);
				let hit = self.search_list_granularity(prev_head, size, align_mask, class);
				if hit.0 != NONE {
					return hit;
				}
			}
			PlacementStrategy::MinTime => {
				if next.0 != NONE {
					let hit = self.fits_granularity(next.0, size, align_mask, class);
					if hit.0 != NONE {
						return hit;
					}
				}
				let tail_hit = self.fits_granularity(self.tail, size, align_mask, class);
				if tail_hit.0 != NONE {
					return tail_hit;
				}
				if next.0 != NONE {
					let rest = self.nodes[next.0 as usize].next_free();
					let hit = self.search_list_granularity(rest, size, align_mask, class);
					if hit.0 != NONE {
						return hit;
					}
				}
				let (prev_head, _) = self.find_free(size);
				let hit = self.search_list_granularity(prev_head, size, align_mask, class);
				if hit.0 != NONE {
					return hit;
				}
			}
			PlacementStrategy::MinOffset => unreachable!(),
		}
		if next.0 == NONE {
			return (NONE, 0);
		}
		let mut start = next.1 + 1;
		loop {
			let (head, bucket) = self.find_next_bucket(start);
			if head == NONE {
				return (NONE, 0);
			}
			let hit = self.search_list_granularity(head, size, align_mask, class);
			if hit.0 != NONE {
				return hit;
			}
			start = bucket + 1;
		}
	}

	#[inline]
	pub(super) fn allocate(
		&mut self,
		size: u64,
		alignment: u64,
		strategy: PlacementStrategy,
	) -> Result<(usize, u64), AllocError> {
		self.allocate_resource(size, alignment, strategy, ResourceClass::Unassigned)
	}

	#[inline]
	pub(super) fn allocate_resource(
		&mut self,
		size: u64,
		alignment: u64,
		strategy: PlacementStrategy,
		class: ResourceClass,
	) -> Result<(usize, u64), AllocError> {
		match self.place_resource(size, alignment, strategy, class) {
			Some((index, serial)) => Ok((index, serial.get())),
			None => Err(self.failure.into()),
		}
	}

	#[cold]
	fn fail(&mut self, error: PlacementError) -> Option<(usize, NonZeroU64)> {
		self.failure = error;
		None
	}

	#[inline]
	fn apply_padding(&mut self, current: u32, offset: u64, padding: u64) {
		let current_index = current as usize;
		let previous = self.nodes[current_index].previous;
		debug_assert!(previous != NONE);
		if self.nodes[previous as usize].state == State::Free {
			let old_size = self.nodes[previous as usize].size;
			let new_size = old_size + padding;
			if list(old_size) != list(new_size) {
				self.remove_free(previous);
				self.nodes[previous as usize].size = new_size;
				self.insert_free(previous);
			} else {
				self.nodes[previous as usize].size = new_size;
				self.free_bytes += padding;
			}
		} else {
			let prefix = self.node(Node::new(
				self.nodes[current_index].offset,
				padding,
				previous,
				current,
			));
			self.nodes[previous as usize].next = prefix;
			self.nodes[current_index].previous = prefix;
			self.insert_free(prefix);
		}
		self.nodes[current_index].offset = offset;
		self.nodes[current_index].size -= padding;
	}

	// Generations start at one and never wrap. Only this niche-filled Option is
	// returned in two registers: a Result is written through memory and re-read
	// with mismatched widths by callers, which stalls store forwarding. Failure
	// records its reason in `failure` before returning None.
	fn place_resource(
		&mut self,
		size: u64,
		alignment: u64,
		strategy: PlacementStrategy,
		class: ResourceClass,
	) -> Option<(usize, NonZeroU64)> {
		if size == 0 || !alignment.is_power_of_two() {
			return self.fail(PlacementError::InvalidRequest);
		}
		let (Some(serial), Some(next_serial)) = (
			NonZeroU64::new(self.next_serial),
			self.next_serial.checked_add(1),
		) else {
			return self.fail(PlacementError::SerialExhausted);
		};
		if size > self.free_bytes + self.nodes[self.tail as usize].size {
			return self.fail(PlacementError::OutOfSpace);
		}
		let align_mask = alignment - 1;
		let (current, offset) = if !self.needs_granularity(class) {
			self.choose_simple(size, align_mask, strategy)
		} else {
			self.choose_granularity(size, align_mask, strategy, class)
		};
		if current == NONE {
			return self.fail(PlacementError::OutOfSpace);
		}
		// At most two new nodes: alignment prefix plus suffix (including empty tail).
		// Search has no mutations; OOM leaves placement and free-list tie order intact.
		let needed = 2usize.saturating_sub(self.recycled_count);
		if needed != 0
			&& (self.nodes.len() > (NONE as usize) - needed || self.nodes.try_reserve(needed).is_err())
		{
			return self.fail(PlacementError::HostAllocationFailed);
		}
		if current != self.tail {
			self.remove_free(current);
		}
		let current_index = current as usize;
		let padding = offset - self.nodes[current_index].offset;
		if padding != 0 {
			self.apply_padding(current, offset, padding);
		}
		let remaining = self.nodes[current_index].size - size;
		if remaining != 0 || current == self.tail {
			let next = self.nodes[current_index].next;
			let suffix = self.node(Node::new(offset + size, remaining, current, next));
			self.nodes[current_index].next = suffix;
			self.nodes[current_index].size = size;
			if current == self.tail {
				self.tail = suffix;
				self.nodes[suffix as usize].state = State::Free;
			} else {
				self.nodes[next as usize].previous = suffix;
				self.insert_free(suffix);
			}
		}
		let node = &mut self.nodes[current_index];
		node.state = State::Taken;
		node.serial = serial.get();
		node.user_data = 0;
		node.class = class;
		if self.granularity.0 != Some(1) {
			self.add_class_count(class);
		}
		self.next_serial = next_serial;
		self.allocations += 1;
		Some((current_index, serial))
	}

	#[inline(always)]
	fn node(&mut self, node: Node) -> u32 {
		if self.recycled == NONE {
			let index = self.nodes.len() as u32;
			self.nodes.push_reserved(node);
			index
		} else {
			let index = self.recycled;
			self.recycled = self.nodes[index as usize].next_free();
			self.recycled_count -= 1;
			self.nodes[index as usize] = node;
			index
		}
	}

	#[inline(always)]
	fn recycle(&mut self, index: u32) {
		let node = &mut self.nodes[index as usize];
		node.state = State::Unused;
		node.set_next_free(self.recycled);
		self.recycled = index;
		self.recycled_count += 1;
	}

	#[inline(always)]
	fn insert_free(&mut self, index: u32) {
		let size = self.nodes[index as usize].size;
		let (first, second) = class(size);
		let bucket = first * 32 + second;
		let head = self.heads[bucket];
		let node = &mut self.nodes[index as usize];
		node.state = State::Free;
		node.set_previous_free(NONE);
		node.set_next_free(head);
		if head != NONE {
			self.nodes[head as usize].set_previous_free(index);
		}
		self.heads[bucket] = index;
		self.first_map |= 1u64 << first;
		self.second_maps[first] |= 1u32 << second;
		self.free_count += 1;
		self.free_bytes += size;
	}

	#[inline(always)]
	fn remove_free(&mut self, index: u32) {
		let node = &mut self.nodes[index as usize];
		let (previous, next, size) = (node.previous_free(), node.next_free(), node.size);
		#[cfg(debug_assertions)]
		{
			node.state = State::Taken;
			node.serial = 0;
			node.user_data = 0;
		}
		if next != NONE {
			self.nodes[next as usize].set_previous_free(previous);
		}
		if previous != NONE {
			self.nodes[previous as usize].set_next_free(next);
		} else {
			let (first, second) = class(size);
			self.heads[first * 32 + second] = next;
			if next == NONE {
				self.second_maps[first] &= !(1u32 << second);
				if self.second_maps[first] == 0 {
					self.first_map &= !(1u64 << first);
				}
			}
		}
		self.free_count -= 1;
		self.free_bytes -= size;
	}

	#[inline(always)]
	fn merge(&mut self, current: u32, previous: u32) {
		let node = &self.nodes[previous as usize];
		let (offset, size, before) = (node.offset, node.size, node.previous);
		let target = &mut self.nodes[current as usize];
		target.offset = offset;
		target.size += size;
		target.previous = before;
		if before == NONE {
			self.head = current;
		} else {
			self.nodes[before as usize].next = current;
		}
		self.recycle(previous);
	}

	/// Offset of a placement this metadata has just returned.
	#[inline(always)]
	pub(super) fn offset(&self, index: usize) -> u64 {
		self.nodes[index].offset
	}

	pub(super) fn info(
		&self,
		index: usize,
		serial: u64,
	) -> Result<VirtualAllocationInfo, AllocError> {
		let node = self
			.nodes
			.get(index)
			.filter(|node| node.state == State::Taken && node.serial == serial)
			.ok_or(AllocError::UnknownAllocation)?;
		Ok(VirtualAllocationInfo {
			offset: node.offset,
			size: node.size,
			user_data: node.user_data,
		})
	}

	#[inline]
	pub(super) fn free(&mut self, index: usize, serial: u64) -> Result<(), AllocError> {
		if self.release(index, serial) {
			Ok(())
		} else {
			Err(AllocError::UnknownAllocation)
		}
	}

	// Register-sized result for the out-of-line body; see `place_resource`.
	fn release(&mut self, index: usize, serial: u64) -> bool {
		let Some(node) = self.nodes.get(index) else {
			return false;
		};
		if node.state != State::Taken || node.serial != serial {
			return false;
		}
		let current = index as u32;
		let (previous, next, class) = (node.previous, node.next, node.class);
		if self.granularity.0 != Some(1) {
			self.sub_class_count(class);
		}
		self.allocations -= 1;
		if previous != NONE && self.nodes[previous as usize].state == State::Free {
			self.remove_free(previous);
			self.merge(current, previous);
		}
		if self.nodes[next as usize].state != State::Free {
			self.insert_free(current);
		} else if next == self.tail {
			self.merge(next, current);
		} else {
			self.remove_free(next);
			self.merge(next, current);
			self.insert_free(next);
		}
		true
	}

	pub(super) fn clear(&mut self) {
		self.nodes.clear();
		let mut tail = Node::new(0, self.size, NONE, NONE);
		tail.state = State::Free;
		self.nodes.push_reserved(tail);
		self.head = 0;
		self.tail = 0;
		self.recycled = NONE;
		self.recycled_count = 0;
		self.heads.fill(NONE);
		self.first_map = 0;
		self.second_maps.fill(0);
		self.free_count = 0;
		self.free_bytes = 0;
		self.allocations = 0;
		self.linear_count = 0;
		self.optimal_count = 0;
		self.unknown_count = 0;
		// Preserve the monotonic generation sequence across clear.
	}

	pub(super) fn set_user_data(
		&mut self,
		index: usize,
		serial: u64,
		data: usize,
	) -> Result<(), AllocError> {
		self.info(index, serial)?;
		self.nodes[index].user_data = data;
		Ok(())
	}

	pub(super) fn for_each_allocation(&self, mut visit: impl FnMut(u64, u64, usize)) {
		for node in &self.nodes {
			if node.state == State::Taken && node.serial != 0 {
				visit(node.offset, node.size, node.user_data);
			}
		}
	}

	pub(super) fn for_each_free(&self, mut visit: impl FnMut(u64, u64)) {
		for node in &self.nodes {
			if node.state == State::Free && node.size != 0 {
				visit(node.offset, node.size);
			}
		}
	}

	pub(super) fn free_bytes(&self) -> u64 {
		self.free_bytes + self.nodes[self.tail as usize].size
	}

	pub(super) fn statistics(&self) -> VirtualBlockStats {
		let mut largest = self.nodes[self.tail as usize].size;
		for node in &self.nodes {
			if node.state == State::Free {
				largest = largest.max(node.size);
			}
		}
		let free_bytes = self.free_bytes();
		VirtualBlockStats {
			size: self.size,
			allocation_count: self.allocations,
			allocated_bytes: self.size - free_bytes,
			free_bytes,
			free_region_count: self.free_count + usize::from(self.nodes[self.tail as usize].size != 0),
			largest_free_region: largest,
		}
	}
}

#[cfg(test)]
#[path = "../../../test/rs/mem/test_tlsf.rs"]
mod tests;
