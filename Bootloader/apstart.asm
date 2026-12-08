; Where the other CPUs (application processors) start. The kernel copies this page to
; APSTART_ADDR and sends each CPU a start-up IPI with vector APSTART_ADDR >> 12; the CPU starts
; here in real mode, goes through protected mode into long mode with the kernel's page tables,
; takes the stack and entry the kernel wrote into the parameters at the end of the page, and
; calls the entry with the CPU's number. The kernel starts the CPUs one at a time.

%include "config.inc"

bits 16
org APSTART_ADDR

start:
    cli
    cld
    xor ax, ax
    mov ds, ax
    o32 lgdt [gdt_desc]
    ; Protected mode, with the kernel's CR0 minus paging (caching on, as the kernel has it).
    mov eax, [P_CR0]
    and eax, 0x7FFFFFFF
    or eax, 1
    mov cr0, eax
    jmp dword 0x18:protected

bits 32
protected:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov eax, [P_CR4]
    mov cr4, eax
    mov eax, [P_CR3]
    mov cr3, eax
    mov ecx, 0xC0000080             ; EFER: long mode (and NX) as the kernel has it
    mov eax, [P_EFER]
    mov edx, [P_EFER + 4]
    wrmsr
    mov eax, [P_CR0]
    mov cr0, eax                    ; paging on: long mode (compatibility)
    jmp 0x08:in_long

bits 64
default abs
in_long:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    xor eax, eax
    mov fs, ax
    mov gs, ax
    mov rsp, [P_STACK]
    mov rdi, [P_INDEX]
    mov rax, [P_ENTRY]
    call rax
.stop:
    cli
    hlt
    jmp .stop

align 8
gdt:
    dq 0
    dq 0x00AF9A000000FFFF           ; 0x08 code, 64-bit (the kernel's selector)
    dq 0x00CF92000000FFFF           ; 0x10 data
    dq 0x00CF9A000000FFFF           ; 0x18 code, 32-bit
gdt_desc:
    dw gdt_desc - gdt - 1
    dd gdt

; The parameters the kernel fills in (offsets known to kernel/src/smp.rs).
times APSTART_PARAMS - ($ - $$) db 0
P_CR3:   dq 0
P_CR4:   dq 0
P_CR0:   dq 0
P_EFER:  dq 0
P_STACK: dq 0
P_ENTRY: dq 0
P_INDEX: dq 0
