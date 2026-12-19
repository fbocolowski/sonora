/*
 * AAPCS64 indirect-result (sret) trampolines for calling C++ functions in Apple's Android
 * arm64 libraries that return non-trivial classes (std::shared_ptr, std::string) by value.
 *
 * On x86-64 SysV, the hidden return-slot pointer is passed as the first argument (rdi).
 * On AArch64 AAPCS64, it must be passed in x8 while the explicit arguments start in x0.
 */

.text
.balign 4

/* void lyra_sret_call5(void *fn, void *sret, uintptr_t a0..a4) */
.globl lyra_sret_call5
.type lyra_sret_call5, %function
lyra_sret_call5:
    mov x9, x0
    mov x8, x1
    mov x0, x2
    mov x1, x3
    mov x2, x4
    mov x3, x5
    mov x4, x6
    br  x9
.size lyra_sret_call5, .-lyra_sret_call5

/* void lyra_sret_call9(void *fn, void *sret, const uintptr_t args[9]) */
.globl lyra_sret_call9
.type lyra_sret_call9, %function
lyra_sret_call9:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    sub sp, sp, #16
    mov x9, x0
    mov x8, x1
    mov x10, x2
    ldr x11, [x10, #64]
    str x11, [sp]
    ldp x0, x1, [x10, #0]
    ldp x2, x3, [x10, #16]
    ldp x4, x5, [x10, #32]
    ldp x6, x7, [x10, #48]
    blr x9
    add sp, sp, #16
    ldp x29, x30, [sp], #32
    ret
.size lyra_sret_call9, .-lyra_sret_call9

.section .note.GNU-stack,"",%progbits
