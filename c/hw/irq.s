@ c/hw's IRQ handler (c/hw/SCENE.md): common/crt0.s's only acknowledges,
@ this one calls C too. The BIOS calls it in ARM state and IRQ mode; it
@ acknowledges what is both enabled and requested, in IF and in the BIOS's
@ flags, and hands it to on_irq (Thumb), still in IRQ mode, on its stack.
    .arm
    .align 2
    .global hw_irq
hw_irq:
    ldr r3, =0x04000200
    ldr r2, [r3]                @ IE, and IF in the top half
    and r0, r2, r2, lsr #16     @ enabled and requested
    strh r0, [r3, #2]           @ IF: acknowledged
    ldr r3, =0x03007FF8
    ldrh r1, [r3]
    orr r1, r1, r0
    strh r1, [r3]
    push {lr}
    ldr r3, =on_irq
    mov lr, pc
    bx r3
    pop {lr}
    bx lr
    .pool
