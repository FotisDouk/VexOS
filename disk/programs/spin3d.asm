; spin3d.asm - a lit, spinning 3D cube in a window of its own.
;
; Needs the windowed desktop. The arrow keys turn the cube by hand, Space
; stops and starts the spinning, W switches wireframe, Esc or the close
; button ends it.
; Calls: win_open 0x20, win_event 0x24, win_info 0x23, win_buffer 0x26,
; gfx_clear 0x30, g3d_clear_depth 0x40, g3d_camera 0x41, g3d_light 0x42,
; g3d_mesh 0x43, win_present 0x25, win_close 0x21, sleep 5, exit 0.
; All 3D numbers are 16.16 fixed point: 0x10000 is 1.0, an angle of 0x10000 is
; one full turn. There is no floating point: the cube's corners, the camera
; and the light below are plain integers.

_start:
    mov eax, 0x20
    lea rdi, [title]
    mov esi, title_len
    mov edx, 0x01E00280         ; 640 x 480
    mov r10d, 1
    int 0x80
    cmp rax, -1
    je .no_window

    mov eax, 0x41               ; g3d_camera(handle, record): 9 numbers
    mov edi, 1
    lea rsi, [camera]
    int 0x80
    mov eax, 0x42               ; g3d_light(handle, record): 5 numbers
    mov edi, 1
    lea rsi, [light]
    int 0x80
    mov dword [mesh + 28], 0
    mov r12d, 0                 ; angle around x (turns, 16.16)
    mov r13d, 0                 ; angle around y
    mov r14d, 1                 ; 1 = spinning
    xor r15d, r15d              ; 1 = wireframe

.events:
    mov eax, 0x24
    mov edi, 1
    lea rsi, [event]
    xor edx, edx
    int 0x80
    test rax, rax
    jz .draw
    cmp eax, 9
    je .quit
    cmp eax, 1
    jne .events
    mov eax, [event + 8]
    cmp eax, 27
    je .quit
    cmp eax, 0x100              ; up
    jne .not_up
    sub r12d, 0x800
.not_up:
    cmp eax, 0x101              ; down
    jne .not_down
    add r12d, 0x800
.not_down:
    cmp eax, 0x102              ; left
    jne .not_left
    sub r13d, 0x800
.not_left:
    cmp eax, 0x103              ; right
    jne .not_right
    add r13d, 0x800
.not_right:
    cmp eax, ' '
    jne .not_space
    xor r14d, 1
.not_space:
    cmp eax, 'w'
    jne .events
    xor r15d, 1
    jmp .events

.draw:
    mov eax, 0x23
    mov edi, 1
    int 0x80
    cmp rax, -1
    je .quit
    shr rax, 35
    test al, 1
    jz .sized
    mov eax, 0x26
    mov edi, 1
    int 0x80
.sized:
    test r14d, r14d
    jz .still
    add r13d, 0x180             ; the spin
    add r12d, 0x0A0
.still:
    mov eax, 0x30
    mov edi, 1
    mov esi, 0x00101018
    int 0x80
    mov eax, 0x40               ; g3d_clear_depth
    mov edi, 1
    int 0x80

    mov [mesh + 32], r12d       ; rotation x
    mov [mesh + 36], r13d       ; rotation y
    mov dword [mesh + 12], 0    ; flags: flat shading
    test r15d, r15d
    jz .solid
    mov dword [mesh + 12], 2    ; bit 1 = wireframe
.solid:
    mov eax, 0x43               ; g3d_mesh(handle, record)
    mov edi, 1
    lea rsi, [mesh]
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

title:        db "Spinning cube"
title_len     equ $ - title
need:         db "spin3d: needs the windowed desktop (type 'desktop')", 10
need_len      equ $ - need

; position x y z, target x y z, field of view (1/6 turn = 60 degrees), near, far
camera:
    dd 0, 0, 0x50000, 0, 0, 0, 0x2AAB, 0x1999, 0x640000
; direction toward the light x y z, ambient, diffuse
light:
    dd -0x10000, 0x10000, 0x10000, 0x4000, 0xC000

; The cube: 24 corners (4 per face, each face its own colour) as
; x, y, z (16.16) and 0x00RRGGBB, and 36 indices (2 triangles per face).
vertices:
    dd 65536, -65536, 65536, 0xE04040
    dd 65536, -65536, -65536, 0xE04040
    dd 65536, 65536, -65536, 0xE04040
    dd 65536, 65536, 65536, 0xE04040
    dd -65536, -65536, -65536, 0x40C060
    dd -65536, -65536, 65536, 0x40C060
    dd -65536, 65536, 65536, 0x40C060
    dd -65536, 65536, -65536, 0x40C060
    dd -65536, 65536, 65536, 0x4080F0
    dd 65536, 65536, 65536, 0x4080F0
    dd 65536, 65536, -65536, 0x4080F0
    dd -65536, 65536, -65536, 0x4080F0
    dd -65536, -65536, -65536, 0xF0C040
    dd 65536, -65536, -65536, 0xF0C040
    dd 65536, -65536, 65536, 0xF0C040
    dd -65536, -65536, 65536, 0xF0C040
    dd -65536, -65536, 65536, 0xC060E0
    dd 65536, -65536, 65536, 0xC060E0
    dd 65536, 65536, 65536, 0xC060E0
    dd -65536, 65536, 65536, 0xC060E0
    dd 65536, -65536, -65536, 0x40D0D0
    dd -65536, -65536, -65536, 0x40D0D0
    dd -65536, 65536, -65536, 0x40D0D0
    dd 65536, 65536, -65536, 0x40D0D0
indices:
    dd 0, 1, 2, 0, 2, 3
    dd 4, 5, 6, 4, 6, 7
    dd 8, 9, 10, 8, 10, 11
    dd 12, 13, 14, 12, 14, 15
    dd 16, 17, 18, 16, 18, 19
    dd 20, 21, 22, 20, 22, 23

; The mesh record (64 bytes): vertices address, count, flags, indices
; address, count, reserved, rotation x y z, scale, position x y z.
mesh:
    dq vertices
    dd 24, 0
    dq indices
    dd 36, 0
    dd 0, 0, 0
    dd 0x10000
    dd 0, 0, 0
    dd 0
event:        resb 16
