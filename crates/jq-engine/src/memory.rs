//! Memory that is there before the audio thread uses it. What the system gives becomes real only page by page, as each
//! is touched first, and with little of it left that can take longer than a callback has. So all the audio thread
//! writes to is touched on the thread that makes it.

use std::hint::black_box;
use std::mem::MaybeUninit;

use rtrb::{Consumer, Producer, RingBuffer};

/// `length` times `value`.
pub(crate) fn filled<T: Copy>(value: T, length: usize) -> Vec<T> {
    let mut memory = vec![value; length];
    // (Zeros are not written by `vec!`: the system's memory has them already, once it is real.)
    black_box(&mut memory[..]).fill(value);
    black_box(&mut memory[..]);
    memory
}

/// An empty list with room for `capacity`.
pub(crate) fn room_for<T>(capacity: usize) -> Vec<T> {
    let mut list = Vec::with_capacity(capacity);
    touch(list.spare_capacity_mut());
    list
}

/// Both ends of a queue with room for `capacity`.
pub(crate) fn queue<T>(capacity: usize) -> (Producer<T>, Consumer<T>) {
    let (mut producer, consumer) = RingBuffer::new(capacity);
    if let Ok(mut room) = producer.write_chunk_uninit(capacity) {
        // (Nothing of it is committed: the queue stays empty.)
        let (first, second) = room.as_mut_slices();
        touch(first);
        touch(second);
    }
    (producer, consumer)
}

fn touch<T>(room: &mut [MaybeUninit<T>]) {
    black_box(&mut *room).iter_mut().for_each(|place| *place = MaybeUninit::zeroed());
    black_box(room);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_touched_is_empty_and_has_its_room() {
        assert_eq!(filled(1.5, 3), [1.5; 3]);
        let list = room_for::<String>(5);
        assert!(list.is_empty() && list.capacity() >= 5);
        let (mut producer, mut consumer) = queue::<String>(2);
        assert!(consumer.pop().is_err());
        producer.push("one".into()).unwrap();
        producer.push("two".into()).unwrap();
        assert!(producer.push("three".into()).is_err());
        assert_eq!(consumer.pop().unwrap(), "one");
    }
}
