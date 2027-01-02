//! The adapter's interfaces with the pipes of their current alternate
//! setting, and which of them a handle has claimed. Generic over the WDF
//! handles (`I`: an interface's, `P`: a pipe's), which this code only
//! copies.

use driver_proto::{MAX_PIPES, PIPE_BULK, PIPE_INTERRUPT, PIPE_ISOCHRONOUS, PipeEntry};

use crate::status::{self, NtStatus};

/// Interfaces the driver keeps track of (Bluetooth adapters have 2 to 4)
pub const MAX_INTERFACES: usize = 16;

/// Every table index fits a bit of [`Claims`]
const _: () = assert!(MAX_INTERFACES <= u32::BITS as usize);

/// Of `count` interfaces, how many the table takes and how many it leaves
/// out
pub fn split_count(count: usize) -> (usize, u8) {
    let kept = count.min(MAX_INTERFACES);
    (kept, u8::try_from(count - kept).unwrap_or(u8::MAX))
}

/// The interfaces a handle claimed, by table index. Valid when zeroed: none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Claims(u32);

impl Claims {
    /// Claiming twice is fine (one handle per device). False: no such index.
    #[must_use]
    pub fn add(&mut self, index: usize) -> bool {
        if index >= MAX_INTERFACES {
            return false;
        }
        self.0 |= 1 << index;
        true
    }

    pub fn remove(&mut self, index: usize) {
        if index < MAX_INTERFACES {
            self.0 &= !(1 << index);
        }
    }

    pub fn has(self, index: usize) -> bool {
        index < MAX_INTERFACES && self.0 & (1 << index) != 0
    }
}

/// One endpoint of an interface's current setting
#[derive(Debug, Clone, Copy)]
pub struct Pipe<P> {
    pub entry: PipeEntry,
    pub handle: P,
}

/// An interface and its current setting's pipes
#[derive(Debug, Clone, Copy)]
pub struct Interface<I, P> {
    pub handle: I,
    pub number: u8,
    /// bAlternateSetting of the current setting
    pub alt: u8,
    pub pipes: [Pipe<P>; MAX_PIPES],
    pub pipe_count: usize,
    /// Pipes are being replaced or stopped: new transfers get DEVICE_BUSY
    pub changing: bool,
}

impl<I, P: Copy> Interface<I, P> {
    /// An interface without pipes yet; `none` fills the unused entries
    pub fn new(handle: I, number: u8, alt: u8, none: P) -> Interface<I, P> {
        Interface {
            handle,
            number,
            alt,
            pipes: [Pipe { entry: PipeEntry::default(), handle: none }; MAX_PIPES],
            pipe_count: 0,
            changing: false,
        }
    }

    /// Adds a pipe; false: the table is full
    pub fn push(&mut self, pipe: Pipe<P>) -> bool {
        match self.pipes.get_mut(self.pipe_count) {
            Some(free) => {
                *free = pipe;
                self.pipe_count += 1;
                true
            }
            None => false,
        }
    }

    pub fn pipes(&self) -> &[Pipe<P>] {
        self.pipes.get(..self.pipe_count).unwrap_or(&self.pipes)
    }

    pub fn pipe(&self, address: u8) -> Option<&Pipe<P>> {
        self.pipes().iter().find(|p| p.entry.address == address)
    }
}

/// Every interface of the active configuration
#[derive(Debug)]
pub struct Table<I, P> {
    pub interfaces: [Interface<I, P>; MAX_INTERFACES],
    pub interface_count: usize,
    /// Interfaces the adapter has beyond [`MAX_INTERFACES`], which no handle
    /// can claim ([`split_count`])
    pub left_out: u8,
}

impl<I, P: Copy> Table<I, P> {
    fn used(&self) -> &[Interface<I, P>] {
        self.interfaces.get(..self.interface_count).unwrap_or(&self.interfaces)
    }

    /// The table index of interface number `number`
    pub fn index_of(&self, number: u8) -> Option<usize> {
        self.used().iter().position(|i| i.number == number)
    }

    /// The table index of interface number `number`, if `claims` has it
    pub fn claimed_index(&self, claims: Claims, number: u8) -> Result<usize, NtStatus> {
        self.index_of(number).filter(|&i| claims.has(i)).ok_or(status::INVALID_PARAMETER)
    }

    /// The pipe `address` of a claimed interface's current setting
    fn claimed_pipe(&self, claims: Claims, address: u8) -> Result<(usize, Pipe<P>), NtStatus> {
        self.used()
            .iter()
            .enumerate()
            .filter(|(index, _)| claims.has(*index))
            .find_map(|(index, i)| i.pipe(address).map(|p| (index, *p)))
            .ok_or(status::INVALID_PARAMETER)
    }

    /// The pipe `address` for an abort or reset (any transfer type), with
    /// its interface's index. DEVICE_BUSY while the setting is changing.
    pub fn any_pipe(&self, claims: Claims, address: u8) -> Result<(usize, Pipe<P>), NtStatus> {
        let (index, pipe) = self.claimed_pipe(claims, address)?;
        if self.interfaces[index].changing { Err(status::DEVICE_BUSY) } else { Ok((index, pipe)) }
    }

    /// The pipe `address` for a READ_PIPE or WRITE_PIPE: bulk or interrupt
    pub fn data_pipe(&self, claims: Claims, address: u8) -> Result<(usize, Pipe<P>), NtStatus> {
        let (index, pipe) = self.any_pipe(claims, address)?;
        if matches!(pipe.entry.kind, PIPE_BULK | PIPE_INTERRUPT) {
            Ok((index, pipe))
        } else {
            Err(status::INVALID_PARAMETER)
        }
    }

    /// The pipe `address` for an ISOCH_REGISTER: isochronous
    pub fn isoch_pipe(&self, claims: Claims, address: u8) -> Result<(usize, Pipe<P>), NtStatus> {
        let (_, pipe) = self.claimed_pipe(claims, address)?;
        if pipe.entry.kind != PIPE_ISOCHRONOUS {
            return Err(status::INVALID_PARAMETER);
        }
        self.any_pipe(claims, address)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pipe(address: u8, kind: u8, handle: u32) -> Pipe<u32> {
        Pipe { entry: PipeEntry { address, kind, ..Default::default() }, handle }
    }

    /// Interface 0 with an event and a bulk pipe, interface 1 with an
    /// isochronous one, interface 7 (table index 2) with a bulk OUT pipe
    fn table() -> Table<u32, u32> {
        let mut t = Table { interfaces: [Interface::new(0, 0, 0, 0); MAX_INTERFACES], interface_count: 3, left_out: 0 };
        let pipes: [&[Pipe<u32>]; 3] = [
            &[pipe(0x81, PIPE_INTERRUPT, 1), pipe(0x82, PIPE_BULK, 2)],
            &[pipe(0x83, PIPE_ISOCHRONOUS, 3)],
            &[pipe(0x04, PIPE_BULK, 4)],
        ];
        for (index, (number, pipes)) in [0, 1, 7].into_iter().zip(pipes).enumerate() {
            t.interfaces[index] = Interface::new(10 + index as u32, number, 0, 0);
            assert!(pipes.iter().all(|p| t.interfaces[index].push(*p)));
        }
        t
    }

    fn claims(indexes: &[usize]) -> Claims {
        let mut c = Claims::default();
        assert!(indexes.iter().all(|&i| c.add(i)));
        c
    }

    #[test]
    fn claims_are_by_index_and_bounded() {
        let mut c = claims(&[0, 0, MAX_INTERFACES - 1]);
        assert!(c.has(0) && c.has(MAX_INTERFACES - 1) && !c.has(1));
        for outside in [MAX_INTERFACES, 32, 64, usize::MAX] {
            assert!(!c.add(outside) && !c.has(outside));
            c.remove(outside);
        }
        c.remove(0);
        assert!(!c.has(0) && c.has(MAX_INTERFACES - 1));
    }

    #[test]
    fn interfaces_beyond_the_table_are_counted() {
        assert_eq!(split_count(0), (0, 0));
        assert_eq!(split_count(MAX_INTERFACES), (MAX_INTERFACES, 0));
        assert_eq!(split_count(MAX_INTERFACES + 3), (MAX_INTERFACES, 3));
        assert_eq!(split_count(1000), (MAX_INTERFACES, u8::MAX));
    }

    #[test]
    fn a_pipe_is_only_found_in_a_claimed_interface() {
        let t = table();
        assert_eq!(t.data_pipe(Claims::default(), 0x82).err(), Some(status::INVALID_PARAMETER));
        assert_eq!(t.data_pipe(claims(&[1, 2]), 0x82).err(), Some(status::INVALID_PARAMETER));
        let (index, p) = t.data_pipe(claims(&[0]), 0x82).unwrap();
        assert_eq!((index, p.handle), (0, 2));
        let (index, p) = t.data_pipe(claims(&[2]), 0x04).unwrap();
        assert_eq!((index, p.handle), (2, 4));
        assert_eq!(t.data_pipe(claims(&[0, 1, 2]), 0x99).err(), Some(status::INVALID_PARAMETER));
    }

    #[test]
    fn interfaces_are_named_by_number() {
        let t = table();
        assert_eq!(t.index_of(7), Some(2));
        // Table entries past the count (number 0 when zeroed) do not count
        assert_eq!(t.index_of(2), None);
        assert_eq!(t.claimed_index(claims(&[2]), 7), Ok(2));
        assert_eq!(t.claimed_index(claims(&[0]), 7), Err(status::INVALID_PARAMETER));
        let empty = Table { interface_count: 0, ..table() };
        assert_eq!(empty.index_of(0), None);
        assert!(empty.any_pipe(claims(&[0]), 0x81).is_err());
    }

    #[test]
    fn each_request_takes_only_its_transfer_type() {
        let t = table();
        let all = claims(&[0, 1, 2]);
        assert!(t.data_pipe(all, 0x81).is_ok());
        assert_eq!(t.data_pipe(all, 0x83).err(), Some(status::INVALID_PARAMETER));
        assert!(t.isoch_pipe(all, 0x83).is_ok());
        assert_eq!(t.isoch_pipe(all, 0x82).err(), Some(status::INVALID_PARAMETER));
        assert!(t.any_pipe(all, 0x83).is_ok() && t.any_pipe(all, 0x82).is_ok());
    }

    #[test]
    fn a_changing_interface_is_busy_and_the_others_are_not() {
        let mut t = table();
        t.interfaces[1].changing = true;
        let all = claims(&[0, 1, 2]);
        assert_eq!(t.isoch_pipe(all, 0x83).err(), Some(status::DEVICE_BUSY));
        assert_eq!(t.any_pipe(all, 0x83).err(), Some(status::DEVICE_BUSY));
        assert!(t.data_pipe(all, 0x82).is_ok());
        // Not claimed: the change of another handle's interface is not told
        assert_eq!(t.any_pipe(claims(&[0]), 0x83).err(), Some(status::INVALID_PARAMETER));
    }

    #[test]
    fn a_full_interface_takes_no_more_pipes() {
        let mut i = Interface::new(0u32, 0, 0, 0u32);
        for n in 0..MAX_PIPES {
            assert!(i.push(pipe(n as u8, PIPE_BULK, n as u32)));
        }
        assert!(!i.push(pipe(0xFF, PIPE_BULK, 99)));
        assert_eq!(i.pipes().len(), MAX_PIPES);
        assert!(i.pipe(0xFF).is_none());
    }
}
