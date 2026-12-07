; draw.asm - lines, rectangles, text and the pointer's position in a window.
;
; Needs the windowed desktop. Move the mouse over the window: a cross follows
; the pointer and its position is written at the top (gfx_text), in the
; system 8x16 font at scale 2. Press and release show as a coloured square
; at the pointer; Esc or the close button ends the program.
; Calls: win_open 0x20, win_event 0x24, win_info 0x23, win_buffer 0x26,
; gfx_clear 0x30, gfx_rect 0x32, gfx_line 0x33, gfx_text 0x34, win_present
; 0x25, win_close 0x21.

_start:
    mov eax, 0x20
    lea rdi, [title]
    mov esi, title_len
    mov edx, 0x014001E0         ; 480 x 320
    mov r10d, 1
    int 0x80
    cmp rax, -1
    je .no_window
    mov r12d, 100               ; pointer x
    mov r13d, 100               ; pointer y
    xor r14d, r14d              ; buttons held

.events:
    mov eax, 0x24               ; win_event, poll
    mov edi, 1
    lea rsi, [event]
    xor edx, edx
    int 0x80
    test rax, rax
    jz .draw
    cmp eax, 9
    je .quit
    cmp eax, 1
    je .key
    cmp eax, 2                  ; 2 move, 3 press, 4 release: x at +4, y at +6
    jb .events
    cmp eax, 4
    ja .events
    movsx r12, word [event + 4]
    movsx r13, word [event + 6]
    movzx r14, byte [event + 2] ; buttons held after the event
    jmp .events
.key:
    cmp dword [event + 8], 27
    je .quit
    jmp .events

.draw:
    mov eax, 0x23
    mov edi, 1
    int 0x80
    cmp rax, -1
    je .quit
    mov ebx, eax
    and ebx, 0xFFFF             ; width
    mov rbp, rax
    shr rbp, 16
    and ebp, 0xFFFF             ; height
    shr rax, 35
    test al, 1
    jz .sized
    mov eax, 0x26
    mov edi, 1
    int 0x80
.sized:
    mov eax, 0x30
    mov edi, 1
    mov esi, 0x00181028
    int 0x80

    ; a grid of lines every 40 pixels
    xor r15d, r15d
.vlines:
    mov rsi, r15                ; from (x, 0)
    mov rdx, r15
    mov rax, rbp
    shl rax, 16
    or rdx, rax                 ; to (x, height)
    mov eax, 0x33               ; gfx_line(handle, from, to, colour)
    mov edi, 1
    mov r10d, 0x00302848
    int 0x80
    add r15d, 40
    cmp r15, rbx
    jb .vlines
    xor r15d, r15d
.hlines:
    mov rsi, r15
    shl rsi, 16                 ; from (0, y)
    mov rdx, rbx
    or rdx, rsi                 ; to (width, y)
    mov eax, 0x33
    mov edi, 1
    mov r10d, 0x00302848
    int 0x80
    add r15d, 40
    cmp r15, rbp
    jb .hlines

    ; the cross at the pointer
    mov rsi, r12
    sub rsi, 12
    mov rax, r13
    shl rax, 16
    or rsi, rax                 ; (x - 12, y)
    mov rdx, r12
    add rdx, 12
    or rdx, rax                 ; (x + 12, y)
    mov eax, 0x33
    mov edi, 1
    mov r10d, 0x00C8A0FF
    int 0x80
    mov rsi, r13
    sub rsi, 12
    shl rsi, 16
    or rsi, r12                 ; (x, y - 12)
    mov rdx, r13
    add rdx, 12
    shl rdx, 16
    or rdx, r12                 ; (x, y + 12)
    mov eax, 0x33
    mov edi, 1
    mov r10d, 0x00C8A0FF
    int 0x80

    ; a square while a button is held
    test r14, r14
    jz .no_button
    mov rsi, r12
    sub rsi, 6
    mov rax, r13
    sub rax, 6
    shl rax, 16
    or rsi, rax
    mov rax, 0x000C000C00000000 ; 12 x 12
    or rsi, rax
    mov eax, 0x32
    mov edi, 1
    mov edx, 0x0040E070
    int 0x80
.no_button:

    ; "x=NNN y=NNN" at the top left
    lea rdi, [label + 2]
    mov rax, r12
    call three_digits
    lea rdi, [label + 8]
    mov rax, r13
    call three_digits
    mov eax, 0x34               ; gfx_text(handle, xy, text, length, colours, scale)
    mov edi, 1
    mov esi, 0x00080008         ; at (8, 8)
    lea rdx, [label]
    mov r10d, label_len
    mov r8, 0x00000000FFE0E0E0  ; foreground in the low half, background high half 0 = black
    mov r9d, 2
    int 0x80

    mov eax, 0x25
    mov edi, 1
    xor esi, esi
    int 0x80
    mov eax, 5
    mov edi, 16
    int 0x80
    jmp .events

.quit:
    mov eax, 0x21
    mov edi, 1
    int 0x80
    xor edi, edi
    xor eax, eax
    int 0x80

.no_window:
    mov eax, 1
    lea rdi, [need]
    mov esi, need_len
    int 0x80
    mov edi, 1
    xor eax, eax
    int 0x80

; Writes rax (0-999, larger ones are cut) as three digits at [rdi].
three_digits:
    cmp rax, 999
    jbe .ok
    mov eax, 999
.ok:
    xor edx, edx
    mov ecx, 10
    div rcx
    add dl, '0'
    mov [rdi + 2], dl
    xor edx, edx
    div rcx
    add dl, '0'
    mov [rdi + 1], dl
    add al, '0'
    mov [rdi], al
    ret

title:        db "Drawing"
title_len     equ $ - title
label:        db "x=000 y=000"
label_len     equ $ - label
need:         db "draw: needs the windowed desktop (type 'desktop')", 10
need_len      equ $ - need
event:        resb 16
