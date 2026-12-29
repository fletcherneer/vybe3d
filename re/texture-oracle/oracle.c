// Runs the user's own `Bryce 3D.exe` texture evaluator (@0x5a8170) as ground truth for ours.
// It maps the program's sections where they expect to be, redoes the table writes and maths
// imports its start-up would have done, and calls the evaluator. Nothing of Bryce's is stored
// here: everything comes from the program given on stdin. See README.md.
//
// stdin:  u32 size, then the program file. Then, per texture: the 320-word block, u32 n, and
//         n x 6 doubles (x, y, z, altitude, slope, orientation).
// stdout: per texture, n u32 colours (0x00RRGGBB).
// Exit status: 0 at end of input, 1 on a short read, 2 if the program isn't the one expected.
typedef unsigned int u32;
typedef unsigned char u8;

#define BLOCK_WORDS 320
#define COLOUR_WORD 0xe0  // where the evaluator leaves the colour
#define EVALUATE 0x5a8170
#define KERNELS 0x5af120  // one `mov eax, function` stub per noise kernel
#define PERMUTATION 0x637508
#define TABLES_FROM 0x635000
#define TABLES_TO 0x640000
#define TABLE_CODE 0x4000  // how much code the start-up table writes span
#define ALTITUDE 0x637500
#define SLOPE 0x637358
#define ORIENTATION 0x637388

static long sys3(long n, long a, long b, long c) {
    long r;
    __asm__ volatile("int $0x80" : "=a"(r) : "a"(n), "b"(a), "c"(b), "d"(c) : "memory");
    return r;
}
static void quit(int status) {
    for (;;) sys3(1, status, 0, 0);
}
static int get(void *p, u32 n) {
    u8 *c = p;
    while (n) {
        long r = sys3(3, 0, (long)c, n);
        if (r <= 0) return 0;
        c += r;
        n -= r;
    }
    return 1;
}
static void need(void *p, u32 n) {
    if (!get(p, n)) quit(1);
}
static void put(const void *p, u32 n) {
    const u8 *c = p;
    while (n) {
        long r = sys3(4, 1, (long)c, n);
        if (r <= 0) quit(1);
        c += r;
        n -= r;
    }
}
static u32 le32(const u8 *p) { return p[0] | p[1] << 8 | p[2] << 16 | (u32)p[3] << 24; }

// The maths and vector imports the evaluator reaches, done here.
__asm__(
    ".text\n"
    "m_vcopy: movl %ecx, %eax\n movl 4(%esp), %ecx\n movl (%ecx), %edx\n movl %edx, (%eax)\n ret $4\n"
    "m_vset: movl 12(%esp), %edx\n xorl %eax, %eax\n movb 4(%esp), %ah\n andl $0xff, %edx\n"
    " movb 8(%esp), %al\n shll $8, %eax\n orl %edx, %eax\n movl %eax, (%ecx)\n ret $12\n"
    "m_exp2: fldl 4(%esp)\n fld %st(0)\n frndint\n fxch %st(1)\n fsub %st(1), %st\n f2xm1\n"
    " fld1\n faddp\n fscale\n fstp %st(1)\n ret\n"
    "m_log2: fld1\n fldl 4(%esp)\n fyl2x\n ret\n"
    "m_sqrt: fldl 4(%esp)\n fsqrt\n ret\n"
    "m_sqrtinv: fld1\n fldl 4(%esp)\n fsqrt\n fdivrp\n ret\n"
    "m_floor: subl $8, %esp\n fnstcw (%esp)\n movw (%esp), %ax\n andw $0xf3ff, %ax\n"
    " orw $0x0400, %ax\n movw %ax, 4(%esp)\n fldcw 4(%esp)\n fldl 12(%esp)\n frndint\n"
    " fldcw (%esp)\n addl $8, %esp\n ret\n"
    "m_ftol: subl $12, %esp\n fnstcw (%esp)\n movw (%esp), %ax\n orw $0x0c00, %ax\n"
    " movw %ax, 2(%esp)\n fldcw 2(%esp)\n fistpll 4(%esp)\n fldcw (%esp)\n movl 4(%esp), %eax\n"
    " movl 8(%esp), %edx\n addl $12, %esp\n ret\n"
    "m_fmod: fxch %st(1)\n 1: fprem\n fnstsw %ax\n testw $0x400, %ax\n jnz 1b\n fstp %st(1)\n ret\n"
    "m_pow: fxch %st(1)\n ftst\n fnstsw %ax\n testb $0x40, %ah\n jnz 2f\n fyl2x\n fld %st(0)\n"
    " frndint\n fxch %st(1)\n fsub %st(1), %st\n f2xm1\n fld1\n faddp\n fscale\n fstp %st(1)\n"
    " ret\n 2: fstp %st(1)\n ret\n");
void m_vcopy(void), m_vset(void), m_exp2(void), m_log2(void), m_sqrt(void), m_sqrtinv(void);
void m_floor(void), m_ftol(void), m_fmod(void), m_pow(void);
static const struct { u32 slot; void (*f)(void); } IMPORTS[] = {
    {0x63c3c4, m_vcopy}, {0x63c080, m_vset},  {0x63c0a8, m_exp2},    {0x63c7e4, m_log2},
    {0x63c5d8, m_sqrt},  {0x63c4bc, m_sqrtinv}, {0x63cbc8, m_floor}, {0x63cb88, m_ftol},
    {0x63cbf0, m_fmod},  {0x63cb84, m_pow}};

static u8 file[8 << 20];

static void load(void) {
    u32 size;
    need(&size, 4);
    if (size > sizeof file || size < 0x1000) quit(2);
    need(file, size);
    const u8 *pe = file + le32(file + 0x3c);
    int sections = pe[6] | pe[7] << 8, optional = pe[20] | pe[21] << 8;
    u32 base = le32(pe + 24 + 28), image = le32(pe + 24 + 56);
    u32 args[6] = {base, image, 7, 0x32 /* private, anonymous, fixed */, (u32)-1, 0};
    if (base != 0x400000 || sys3(90 /* mmap */, (long)args, 0, 0) != (long)base) quit(2);
    for (int i = 0; i < sections; i++) {
        const u8 *s = pe + 24 + optional + 40 * i;
        u32 vs = le32(s + 8), va = le32(s + 12), rs = le32(s + 16), ro = le32(s + 20);
        u32 n = rs < vs || !vs ? rs : vs;
        for (u32 k = 0; k < n && ro + k < size; k++) ((u8 *)(base + va))[k] = file[ro + k];
    }
    // The tables a start-up routine writes: every `mov dword [address], value` of it.
    u32 first = 0;
    for (u32 i = 0; !first && i + 10 <= size; i++)
        if (file[i] == 0xc7 && file[i + 1] == 0x05 && le32(file + i + 2) == PERMUTATION) first = i;
    if (!first) quit(2);
    for (u32 i = first; i < first + TABLE_CODE && i + 10 <= size; i++) {
        if (file[i] != 0xc7 || file[i + 1] != 0x05) continue;
        u32 at = le32(file + i + 2);
        if (at >= TABLES_FROM && at < TABLES_TO) *(u32 *)at = le32(file + i + 6);
    }
    for (u32 i = 0; i < sizeof IMPORTS / sizeof *IMPORTS; i++)
        *(u32 *)IMPORTS[i].slot = (u32)IMPORTS[i].f;
}

// A packed noise word as the four words the evaluator runs: kernel, octave mode, detail, dims.
static void runtime(u32 *out, u32 word) {
    static const u32 MODES[13] = {0x5af190, 0x5af270, 0x5af360, 0x5af650, 0x5af8b0, 0x5af750,
                                  0x5af520, 0x5af450, 0x5afa60, 0x5aff60, 0x5afc40, 0x5b0280,
                                  0x5b04f0};
    u32 k = (word >> 2) & 0x3f, rest = word >> 8, mode = rest / 10;
    if (k > 26) k = 6;
    u32 kernel = 0;
    if (k) {
        const u8 *stub = (const u8 *)(*(u32 *)(KERNELS + 4 * k));
        if (stub[0] != 0xb8) quit(2);
        kernel = le32(stub + 1);
    }
    out[0] = kernel;
    out[1] = MODES[mode < 13 ? mode : 0];
    out[2] = rest % 10;
    out[3] = word & 3;
}

void _start_c(void) {
    load();
    static u32 block[BLOCK_WORDS];
    void (*evaluate)(double, double, double, u32 *) = (void *)EVALUATE;
    while (get(block, sizeof block)) {
        for (int c = 0; c < 3; c++) {
            u32 *component = block + 0x14 + 0x44 * c;
            runtime(component + 42, component[2]);
            runtime(component + 64, component[8]);
        }
        // The texture-wide warp: the evaluator takes it when word 0xfc is set.
        runtime(block + 0xfc, block[4]);
        u32 n;
        need(&n, 4);
        for (u32 i = 0; i < n; i++) {
            double q[6];
            need(q, sizeof q);
            *(double *)ALTITUDE = q[3];
            *(double *)SLOPE = q[4];
            *(double *)ORIENTATION = q[5];
            evaluate(q[0], q[1], q[2], block);
            u32 colour = block[COLOUR_WORD] & 0xffffff;
            put(&colour, 4);
        }
    }
    quit(0);
}
__asm__(".globl _start\n_start: andl $-16, %esp\n finit\n call _start_c\n");
