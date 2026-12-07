; window.asm - a window of your own: a square bounces around in it.
;
; Needs the windowed desktop (type 'desktop', open a terminal, run 'window').
; Calls used (syscalls.txt): win_open 0x20, win_event 0x24, win_info 0x23,
; win_buffer 0x26, gfx_clear 0x30, gfx_rect 0x32, win_present 0x25,
; win_close 0x21, sleep 5, exit 0. The window's handle is always 1.
; Esc or the window's close button ends it. Drag the window's edges: the
; square follows the new size (the program asks for the size every frame).

_start:
    mov eax, 0x20               ; win_open(title, length, size, flags)
    lea rdi, [title]
    mov esi, title_len
    mov edx, 0x00C80140         ; size = width | height << 16 = 320 x 200
    mov r10d, 1                 ; flags: bit 0 = the user may resize it
    int 0x80
    cmp rax, -1
    je .no_window

    mov r12d, 20                ; x of the square
    mov r13d, 30                ; y
    mov r14d, 3                 ; speed in x
    mov r15d, 2                 ; speed in y

.frame:
.events:
    mov eax, 0x24               ; win_event(handle, record, timeout 0 = poll)
    mov edi, 1
    lea rsi, [event]
    xor edx, edx
    int 0x80
    test rax, rax
    jz .draw                    ; 0 = no event waiting
    cmp eax, 9                  ; 9 = the window was asked to close
    je .quit
    cmp eax, 1                  ; 1 = a key; its code is at +8
    jne .events
    cmp dword [event + 8], 27   ; Esc
    je .quit
    jmp .events

.draw:
    mov eax, 0x23               ; win_info(handle) -> width, height, flags << 32
    mov edi, 1
    int 0x80
    cmp rax, -1
    je .quit
    mov ebx, eax
    and ebx, 0xFFFF             ; rbx = width
    mov rbp, rax
    shr rbp, 16
    and ebp, 0xFFFF             ; rbp = height
    shr rax, 35
    test al, 1                  ; flag 8: the back buffer is the old size
    jz .sized
    mov eax, 0x26               ; win_buffer: make it the client's size
    mov edi, 1
    int 0x80
.sized:

    add r12, r14                ; move and bounce
    lea rax, [rbx - 24]
    cmp r12, rax
    jle .x_low
    mov r12, rax
    neg r14
.x_low:
    test r12, r12
    jns .x_ok
    xor r12d, r12d
    neg r14
.x_ok:
    add r13, r15
    lea rax, [rbp - 24]
    cmp r13, rax
    jle .y_low
    mov r13, rax
    neg r15
.y_low:
    test r13, r13
    jns .y_ok
    xor r13d, r13d
    neg r15
.y_ok:

    mov eax, 0x30               ; gfx_clear(handle, 0x00RRGGBB)
    mov edi, 1
    mov esi, 0x00101820
    int 0x80

    mov rsi, r12                ; the rectangle: x | y << 16 | w << 32 | h << 48
    mov rax, r13
    shl rax, 16
    or rsi, rax
    mov rax, 0x0018001800000000 ; 24 wide, 24 high
    or rsi, rax
    mov eax, 0x32               ; gfx_rect(handle, rect, colour)
    mov edi, 1
    mov edx, 0x00F0A020
    int 0x80

    mov eax, 0x25               ; win_present(handle, rect 0 = all of it)
    mov edi, 1
    xor esi, esi
    int 0x80

    mov eax, 5                  ; sleep(16): about 60 frames a second
    mov edi, 16
    int 0x80
    jmp .frame

.quit:
    mov eax, 0x21               ; win_close(handle)
    mov edi, 1
    int 0x80
    xor edi, edi
    xor eax, eax                ; exit(0)
    int 0x80

.no_window:
    mov eax, 1
    lea rdi, [need]
    mov esi, need_len
    int 0x80
    mov edi, 1
    xor eax, eax                ; exit(1)
    int 0x80

title:        db "Bouncing square"
title_len     equ $ - title
need:         db "window: needs the windowed desktop (type 'desktop')", 10
need_len      equ $ - need
event:        resb 16
