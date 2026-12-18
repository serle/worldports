//! The list object of a library set: the bytes of an ELF shared object whose only content is the
//! list of libraries it needs. The dynamic linker, opening it, loads every one into one scope.

use core::ffi::CStr;
use std::vec::Vec;

/// The CPU a list object is written for: the dynamic linker loads only its own machine's, and
/// each machine marks an object as fit for its control-flow protections in its own way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Machine {
    /// x86-64 (`EM_X86_64`).
    X86_64,
    /// 64-bit Arm (`EM_AARCH64`).
    Aarch64,
}

impl Machine {
    /// The machine this crate is built for.
    pub(super) const HOST: Self = if cfg!(target_arch = "aarch64") { Self::Aarch64 } else { Self::X86_64 };

    /// The header's `e_machine`.
    const fn code(self) -> u16 {
        match self {
            Self::X86_64 => 62,
            Self::Aarch64 => 183,
        }
    }

    /// The GNU property that says the object's code keeps the machine's control-flow
    /// protections, as (type, bits): `GNU_PROPERTY_X86_FEATURE_1_AND` with IBT and SHSTK, or
    /// `GNU_PROPERTY_AARCH64_FEATURE_1_AND` with BTI, PAC and GCS. A process that enforces one
    /// refuses an object without its bit. The object holds no code, so the claim is true.
    const fn protections(self) -> (u32, u32) {
        match self {
            Self::X86_64 => (0xc000_0002, 0x3),
            Self::Aarch64 => (0xc000_0000, 0x7),
        }
    }
}

/// The size of the ELF header (`Elf64_Ehdr`).
const HEADER: u16 = 64;
/// The size of one program header (`Elf64_Phdr`).
const PROGRAM_HEADER: u16 = 56;
/// The program headers written: `PT_LOAD`, `PT_DYNAMIC`, `PT_GNU_STACK`, `PT_GNU_PROPERTY`.
const PROGRAM_HEADERS: u16 = 4;
/// The size of one dynamic entry (`Elf64_Dyn`).
const DYNAMIC_ENTRY: usize = 16;
/// The dynamic entries beside the `DT_NEEDED` ones: `DT_SONAME`, `DT_STRTAB`, `DT_STRSZ`,
/// `DT_SYMTAB`, `DT_SYMENT`, `DT_NULL`.
const FIXED_ENTRIES: usize = 6;
/// The size of the property note: its header, the name `GNU`, and one property.
const NOTE: usize = 32;
/// The size of one symbol (`Elf64_Sym`).
const SYMBOL: usize = 24;

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_GNU_STACK: u32 = 0x6474_e551;
const PT_GNU_PROPERTY: u32 = 0x6474_e553;
const PF_W: u32 = 2;
const PF_R: u32 = 4;
const DT_NULL: u64 = 0;
const DT_NEEDED: u64 = 1;
const DT_STRTAB: u64 = 5;
const DT_SYMTAB: u64 = 6;
const DT_STRSZ: u64 = 10;
const DT_SYMENT: u64 = 11;
const DT_SONAME: u64 = 14;
/// The note type of a GNU property note (`NT_GNU_PROPERTY_TYPE_0`).
const NT_GNU_PROPERTY: u32 = 5;

/// Appends one program header whose bytes lie at `offset` in the file and at the same address in
/// memory: the one loaded segment maps the file from address 0.
fn program_header(out: &mut Vec<u8>, kind: u32, flags: u32, offset: usize, size: usize, align: u64) {
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    // p_offset, p_vaddr, p_paddr, p_filesz, p_memsz, p_align.
    for field in [offset as u64, offset as u64, offset as u64, size as u64, size as u64, align] {
        out.extend_from_slice(&field.to_le_bytes());
    }
}

/// Returns the bytes of the list object named `soname` that needs `members`, in that order, for
/// `machine`.
///
/// In file order: the ELF header; four program headers (`PT_LOAD` of the whole file, read-only;
/// `PT_DYNAMIC`; `PT_GNU_STACK`, without which the linker assumes the object wants an executable
/// stack; `PT_GNU_PROPERTY`); the dynamic section (one `DT_NEEDED` per member, then `DT_SONAME`,
/// `DT_STRTAB`, `DT_STRSZ`, `DT_SYMTAB`, `DT_SYMENT`, `DT_NULL`); the property note; one null
/// symbol; the string table. It has no code, no section header, no hash table and no relocation.
///
/// The symbol table is there though no symbol is: glibc's relocation step reads its address
/// without asking whether one was given.
pub(super) fn list_object(machine: Machine, soname: &CStr, members: &[&CStr]) -> Vec<u8> {
    // Offset 0 of a string table is the empty name; every name after it ends in its NUL.
    let mut strings = Vec::from([0u8]);
    let mut dynamic: Vec<(u64, u64)> = Vec::with_capacity(members.len() + FIXED_ENTRIES);
    for (tag, name) in members.iter().map(|member| (DT_NEEDED, member)).chain([(DT_SONAME, &soname)]) {
        dynamic.push((tag, strings.len() as u64));
        strings.extend_from_slice(name.to_bytes_with_nul());
    }
    let dynamic_at = usize::from(HEADER + PROGRAM_HEADERS * PROGRAM_HEADER);
    let dynamic_len = (members.len() + FIXED_ENTRIES) * DYNAMIC_ENTRY;
    let note_at = dynamic_at + dynamic_len;
    let symbols_at = note_at + NOTE;
    let strings_at = symbols_at + SYMBOL;
    let len = strings_at + strings.len();
    dynamic.extend([
        (DT_STRTAB, strings_at as u64),
        (DT_STRSZ, strings.len() as u64),
        (DT_SYMTAB, symbols_at as u64),
        (DT_SYMENT, SYMBOL as u64),
        (DT_NULL, 0),
    ]);

    let mut out = Vec::with_capacity(len);
    // e_ident: the magic, ELFCLASS64, ELFDATA2LSB, EV_CURRENT, ELFOSABI_SYSV, ABI version 0, padding.
    out.extend_from_slice(&[0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&3u16.to_le_bytes()); // e_type: ET_DYN
    out.extend_from_slice(&machine.code().to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // e_version
    out.extend_from_slice(&0u64.to_le_bytes()); // e_entry
    out.extend_from_slice(&u64::from(HEADER).to_le_bytes()); // e_phoff
    out.extend_from_slice(&0u64.to_le_bytes()); // e_shoff: no section headers
    out.extend_from_slice(&0u32.to_le_bytes()); // e_flags
    // e_ehsize, e_phentsize, e_phnum, e_shentsize, e_shnum, e_shstrndx.
    for field in [HEADER, PROGRAM_HEADER, PROGRAM_HEADERS, 0, 0, 0] {
        out.extend_from_slice(&field.to_le_bytes());
    }
    program_header(&mut out, PT_LOAD, PF_R, 0, len, 0x1000);
    program_header(&mut out, PT_DYNAMIC, PF_R, dynamic_at, dynamic_len, 8);
    program_header(&mut out, PT_GNU_STACK, PF_R | PF_W, 0, 0, 16);
    program_header(&mut out, PT_GNU_PROPERTY, PF_R, note_at, NOTE, 8);
    for (tag, value) in dynamic {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }
    // The note: namesz 4, descsz 16, its type, the name; then one property: its type, datasz 4,
    // the bits, and padding to the 8-byte boundary.
    let (property, bits) = machine.protections();
    for field in [4u32, 16, NT_GNU_PROPERTY, u32::from_le_bytes(*b"GNU\0"), property, 4, bits, 0] {
        out.extend_from_slice(&field.to_le_bytes());
    }
    out.extend_from_slice(&[0u8; SYMBOL]);
    out.extend_from_slice(&strings);
    debug_assert_eq!(out.len(), len, "the offsets written are those of the bytes written");
    out
}

#[cfg(test)]
mod tests {
    use core::ffi::CStr;
    use std::vec::Vec;

    use super::{DT_NEEDED, DT_NULL, DT_SONAME, DT_STRSZ, DT_STRTAB, DT_SYMENT, DT_SYMTAB, Machine, list_object};

    fn u16_at(bytes: &[u8], at: usize) -> u16 {
        u16::from_le_bytes(bytes[at..at + 2].try_into().expect("two bytes"))
    }
    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
    }
    fn u64_at(bytes: &[u8], at: usize) -> u64 {
        u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight bytes"))
    }
    fn at(bytes: &[u8], offset: u64) -> usize {
        let offset = usize::try_from(offset).expect("an offset in the file");
        assert!(offset <= bytes.len(), "the offset {offset} lies in the file's {} bytes", bytes.len());
        offset
    }

    /// The program header of kind `kind`: (flags, offset, address, file size, memory size, alignment).
    fn program_header(bytes: &[u8], kind: u32) -> (u32, u64, u64, u64, u64, u64) {
        let count = usize::from(u16_at(bytes, 56));
        let header = (0..count).map(|i| 64 + i * 56).find(|&h| u32_at(bytes, h) == kind).expect("the program header is written");
        assert_eq!(u64_at(bytes, header + 16), u64_at(bytes, header + 24), "p_vaddr is p_paddr");
        (
            u32_at(bytes, header + 4),
            u64_at(bytes, header + 8),
            u64_at(bytes, header + 16),
            u64_at(bytes, header + 32),
            u64_at(bytes, header + 40),
            u64_at(bytes, header + 48),
        )
    }

    /// The dynamic section's entries, up to and with its `DT_NULL`.
    fn dynamic(bytes: &[u8]) -> Vec<(u64, u64)> {
        let (_, offset, _, size, _, _) = program_header(bytes, super::PT_DYNAMIC);
        let entries: Vec<(u64, u64)> = (0..at(bytes, size) / 16)
            .map(|i| at(bytes, offset) + i * 16)
            .map(|e| (u64_at(bytes, e), u64_at(bytes, e + 8)))
            .collect();
        assert_eq!(entries.last(), Some(&(DT_NULL, 0)), "the section ends at its DT_NULL");
        assert_eq!(entries.iter().filter(|(tag, _)| *tag == DT_NULL).count(), 1);
        entries
    }

    /// The value of the one dynamic entry tagged `tag`.
    fn entry(bytes: &[u8], tag: u64) -> u64 {
        let mut found = dynamic(bytes).into_iter().filter(|(t, _)| *t == tag);
        let value = found.next().expect("the entry is written").1;
        assert!(found.next().is_none(), "the tag {tag} is written once");
        value
    }

    /// The name at `offset` of the string table.
    fn name(bytes: &[u8], offset: u64) -> &CStr {
        let table = at(bytes, entry(bytes, DT_STRTAB));
        let table = &bytes[table..table + at(bytes, entry(bytes, DT_STRSZ))];
        CStr::from_bytes_until_nul(&table[at(table, offset)..]).expect("a name ends inside the table")
    }

    const SET: &CStr = c"worldports-set-1";
    const MEMBERS: [&CStr; 2] = [c"libtoy_a.so.1", c"libtoy_b.so.1"];

    /// Every byte of the smallest set, one member with a one-letter name: a change to any of them
    /// is a change to what the linker is given.
    #[test]
    fn the_object_of_one_member_is_these_bytes() {
        #[rustfmt::skip]
        let expected: [u8; 461] = [
            // The ELF header.
            0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            3, 0, 62, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 64, 0, 56, 0, 4, 0, 0, 0, 0, 0, 0, 0,
            // PT_LOAD, read-only: the whole file at address 0, aligned to a page.
            1, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0xcd, 1, 0, 0, 0, 0, 0, 0, 0xcd, 1, 0, 0, 0, 0, 0, 0,
            0, 0x10, 0, 0, 0, 0, 0, 0,
            // PT_DYNAMIC, read-only: seven entries at 288.
            2, 0, 0, 0, 4, 0, 0, 0, 0x20, 1, 0, 0, 0, 0, 0, 0,
            0x20, 1, 0, 0, 0, 0, 0, 0, 0x20, 1, 0, 0, 0, 0, 0, 0,
            112, 0, 0, 0, 0, 0, 0, 0, 112, 0, 0, 0, 0, 0, 0, 0,
            8, 0, 0, 0, 0, 0, 0, 0,
            // PT_GNU_STACK, read and write, not execute.
            0x51, 0xe5, 0x74, 0x64, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            16, 0, 0, 0, 0, 0, 0, 0,
            // PT_GNU_PROPERTY: the note at 400.
            0x53, 0xe5, 0x74, 0x64, 4, 0, 0, 0, 0x90, 1, 0, 0, 0, 0, 0, 0,
            0x90, 1, 0, 0, 0, 0, 0, 0, 0x90, 1, 0, 0, 0, 0, 0, 0,
            32, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0, 0, 0, 0, 0, 0,
            8, 0, 0, 0, 0, 0, 0, 0,
            // The dynamic section: DT_NEEDED "m", DT_SONAME "s", DT_STRTAB 456, DT_STRSZ 5,
            // DT_SYMTAB 432, DT_SYMENT 24, DT_NULL.
            1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0,
            14, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0,
            5, 0, 0, 0, 0, 0, 0, 0, 0xc8, 1, 0, 0, 0, 0, 0, 0,
            10, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0,
            6, 0, 0, 0, 0, 0, 0, 0, 0xb0, 1, 0, 0, 0, 0, 0, 0,
            11, 0, 0, 0, 0, 0, 0, 0, 24, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            // The note: GNU_PROPERTY_X86_FEATURE_1_AND with IBT and SHSTK.
            4, 0, 0, 0, 16, 0, 0, 0, 5, 0, 0, 0, b'G', b'N', b'U', 0,
            2, 0, 0, 0xc0, 4, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0,
            // The null symbol.
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0,
            // The string table: "", "m", "s".
            0, b'm', 0, b's', 0,
        ];
        assert_eq!(list_object(Machine::X86_64, c"s", &[c"m"]), expected);
    }

    #[test]
    fn the_header_describes_a_shared_object_with_four_program_headers_and_no_sections() {
        let bytes = list_object(Machine::X86_64, SET, &MEMBERS);
        assert_eq!(&bytes[..16], &[0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!((u16_at(&bytes, 16), u16_at(&bytes, 18), u32_at(&bytes, 20)), (3, 62, 1), "ET_DYN, EM_X86_64, EV_CURRENT");
        assert_eq!((u64_at(&bytes, 24), u64_at(&bytes, 32), u64_at(&bytes, 40)), (0, 64, 0), "no entry, headers at 64, no sections");
        assert_eq!([52, 54, 56, 58, 60, 62].map(|field| u16_at(&bytes, field)), [64, 56, 4, 0, 0, 0]);
    }

    #[test]
    fn one_read_only_segment_maps_the_whole_file_and_the_stack_is_not_executable() {
        let bytes = list_object(Machine::X86_64, SET, &MEMBERS);
        let len = bytes.len() as u64;
        assert_eq!(program_header(&bytes, super::PT_LOAD), (super::PF_R, 0, 0, len, len, 0x1000));
        let (stack_flags, ..) = program_header(&bytes, super::PT_GNU_STACK);
        assert_eq!(stack_flags, super::PF_R | super::PF_W, "PF_X is not set");
        let (flags, offset, address, size, ..) = program_header(&bytes, super::PT_DYNAMIC);
        assert_eq!((flags, offset, address, size), (super::PF_R, 288, 288, (2 + 6) * 16));
    }

    #[test]
    fn the_dynamic_section_needs_each_member_in_order_and_then_names_the_object() {
        let bytes = list_object(Machine::X86_64, SET, &MEMBERS);
        let entries = dynamic(&bytes);
        let tags: Vec<u64> = entries.iter().map(|(tag, _)| *tag).collect();
        assert_eq!(tags, [DT_NEEDED, DT_NEEDED, DT_SONAME, DT_STRTAB, DT_STRSZ, DT_SYMTAB, DT_SYMENT, DT_NULL]);
        let needed: Vec<&CStr> = entries.iter().filter(|(tag, _)| *tag == DT_NEEDED).map(|(_, offset)| name(&bytes, *offset)).collect();
        assert_eq!(needed, MEMBERS);
        assert_eq!(name(&bytes, entry(&bytes, DT_SONAME)), SET);
        assert_eq!(name(&bytes, 0), c"", "offset 0 is the empty name");
    }

    #[test]
    fn the_tables_lie_inside_the_file_in_order_and_the_string_table_ends_it() {
        let bytes = list_object(Machine::X86_64, SET, &MEMBERS);
        let (_, note, _, note_len, _, note_align) = program_header(&bytes, super::PT_GNU_PROPERTY);
        let (symbols, strings, strings_len) = (entry(&bytes, DT_SYMTAB), entry(&bytes, DT_STRTAB), entry(&bytes, DT_STRSZ));
        assert_eq!((note, note_len, note_align), (288 + 8 * 16, 32, 8));
        assert_eq!(symbols, note + note_len);
        assert_eq!(entry(&bytes, DT_SYMENT), 24);
        assert!(bytes[at(&bytes, symbols)..at(&bytes, symbols) + 24].iter().all(|&b| b == 0), "the one symbol is the null symbol");
        assert_eq!(strings, symbols + 24);
        assert_eq!(strings + strings_len, bytes.len() as u64);
        assert_eq!(strings_len, 1 + MEMBERS.iter().chain([&SET]).map(|n| n.to_bytes_with_nul().len() as u64).sum::<u64>());
    }

    #[test]
    fn the_note_marks_the_object_fit_for_shadow_stacks_and_branch_tracking() {
        let bytes = list_object(Machine::X86_64, SET, &MEMBERS);
        let (_, note, ..) = program_header(&bytes, super::PT_GNU_PROPERTY);
        let note = at(&bytes, note);
        let words: Vec<u32> = (0..8).map(|i| u32_at(&bytes, note + i * 4)).collect();
        assert_eq!(words, [4, 16, 5, u32::from_le_bytes(*b"GNU\0"), 0xc000_0002, 4, 0x3, 0]);
    }

    /// The object for 64-bit Arm is the x86-64 one but for its machine, its property's type and
    /// its property's bits.
    #[test]
    fn the_two_machines_objects_differ_in_three_bytes() {
        let (x86, arm) = (list_object(Machine::X86_64, SET, &MEMBERS), list_object(Machine::Aarch64, SET, &MEMBERS));
        assert_eq!(x86.len(), arm.len());
        let (_, note, ..) = program_header(&x86, super::PT_GNU_PROPERTY);
        let note = at(&x86, note);
        let differing: Vec<(usize, u8, u8)> = x86.iter().zip(&arm).enumerate().filter(|(_, (a, b))| a != b).map(|(i, (a, b))| (i, *a, *b)).collect();
        assert_eq!(differing, [(18, 62, 183), (note + 16, 2, 0), (note + 24, 3, 7)]);
        assert_eq!((u16_at(&arm, 18), u32_at(&arm, note + 16), u32_at(&arm, note + 24)), (183, 0xc000_0000, 0x7));
    }

    /// The sizes the linker was first seen to accept, by the layout's own arithmetic: 288 bytes
    /// of headers, 16 per dynamic entry, the note, the symbol, and the names.
    #[test]
    fn the_size_is_the_fixed_parts_and_seventeen_bytes_and_its_name_for_each_member() {
        let fixed = 64 + 4 * 56 + 6 * 16 + 32 + 24 + 1;
        assert_eq!(list_object(Machine::X86_64, c"", &[]).len(), fixed + 1);
        let two = list_object(Machine::X86_64, c"toy-set-of-two.so.01", &MEMBERS);
        assert_eq!(two.len(), 522);
        assert_eq!(two.len(), fixed + 21 + 2 * (16 + 14));
        let ten: Vec<&CStr> = MEMBERS.iter().copied().cycle().take(10).collect();
        assert_eq!(list_object(Machine::X86_64, SET, &ten).len(), fixed + 17 + 10 * (16 + 14));
    }

    #[test]
    fn the_host_is_one_of_the_two_machines() {
        assert_eq!(Machine::HOST, if cfg!(target_arch = "aarch64") { Machine::Aarch64 } else { Machine::X86_64 });
    }
}
