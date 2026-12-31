/* loom: weavers run little programs (motifs) that throw shuttles and lift
 * heddles to fill bolts of cloth for a book of orders. Invented for
 * docs/research/ir-unseen.md; its structs are drawn by layout.py. */
#include "gba.h"
#include "draw.h"
#include "layout.h"

#define COUNT(s, f) ((s32)(sizeof(((struct s *)0)->f) / sizeof(((struct s *)0)->f[0])))
#define NYARN 6
#define NMOTIF 5
#define NBUCKET 4
#define NORDER 8
#define NFAULT 10

enum { OP_END, OP_THROW, OP_PICK, OP_LIFT, OP_LOOP, OP_CALL, OP_BACK, OP_SHIFT, OP_REST };

struct Mill gMill;
struct Yarn gYarns[NYARN];
struct Motif gMotifs[NMOTIF];
struct Motif *gBuckets[NBUCKET];
struct Order gOrders[NORDER];
EWRAM struct Bolt gBolts[3];
struct Fault gFaults[NFAULT];
u32 gFaultCount;
u32 gTick;
s32 gFame;
/* Filled in at start: a layout drawn by lot has no positional constants. */
struct Step gCode[NMOTIF][8];

static const u8 kScript[NMOTIF][8] = {
    { OP_PICK, OP_THROW, OP_LIFT, OP_THROW, OP_LOOP, OP_END, OP_END, OP_END },
    { OP_THROW, OP_SHIFT, OP_THROW, OP_CALL, OP_LOOP, OP_END, OP_END, OP_END },
    { OP_LIFT, OP_LIFT, OP_THROW, OP_BACK, OP_END, OP_END, OP_END, OP_END },
    { OP_PICK, OP_REST, OP_THROW, OP_THROW, OP_SHIFT, OP_LOOP, OP_END, OP_END },
    { OP_SHIFT, OP_CALL, OP_CALL, OP_THROW, OP_END, OP_END, OP_END, OP_END },
};

void fault_log(u32 weaver, u32 code)
{
    struct Fault *f;

    if (gFaultCount >= NFAULT)
        gFaultCount = 0;
    f = &gFaults[gFaultCount++];
    f->code = code;
    f->weaver = weaver;
    f->when = gTick;
}

u32 fault_recent(u32 code, u32 within)
{
    struct Fault *f = gFaults;
    u32 n = 0, i;

    for (i = 0; i < NFAULT; i++, f++)
        if (f->code == code && gTick - f->when < within)
            n++;
    return n;
}

void motif_add(struct Motif *m, u32 key, const struct Step *code, u32 wide)
{
    struct Motif **b = &gBuckets[key % NBUCKET];

    m->key = key;
    m->code = code;
    m->wide = wide;
    m->uses = 0;
    m->chain = *b;
    *b = m;
}

struct Motif *motif_find(u32 key)
{
    struct Motif *m;

    for (m = gBuckets[key % NBUCKET]; m != 0; m = m->chain)
        if (m->key == key) {
            m->uses++;
            return m;
        }
    return 0;
}

void yarn_spend(struct Yarn *y, s32 n)
{
    if (y->left < n)
        y->left = 0;
    else
        y->left -= n;
}

struct Yarn *yarn_fullest(void)
{
    struct Yarn *best = gYarns;
    s32 i;

    for (i = 1; i < NYARN; i++)
        if (gYarns[i].left > best->left)
            best = &gYarns[i];
    return best;
}

/* One heddle worn a little more each lift, and due for oil when it is. */
void heddle_lift(struct Heddle *h, u32 by)
{
    h->lift = by;
    h->wear++;
    h->parity ^= 1;
    if (h->wear > 1000) {
        h->due = gTick;
        h->wear = 0;
        h->hold = 3;
    }
}

u32 heddles_ready(const struct Heddle *h, s32 n)
{
    u32 r = 0;

    while (n-- > 0) {
        if (h->hold == 0 && h->parity)
            r += h->lift;
        h++;
    }
    return r;
}

void bolt_clear(struct Bolt *b, struct Order *o)
{
    s32 i;

    for (i = 0; i < COUNT(Bolt, cells); i++)
        b->cells[i] = 0;
    b->used = 0;
    b->grade = 100;
    b->owner = o;
}

s32 bolt_push(struct Bolt *b, u16 cell)
{
    if (b->used >= COUNT(Bolt, cells))
        return 0;
    if (b->used != 0 && b->cells[b->used - 1] == cell)
        b->grade -= 2;
    b->cells[b->used] = cell;
    b->used++;
    return 1;
}

s32 shuttle_throw(struct Shuttle *s, struct Bolt *b)
{
    struct Yarn *y = s->yarn;

    if (s->snagged) {
        s->snagged--;
        return 0;
    }
    if (y == 0 || y->left == 0)
        return -1;
    s->lane += s->way;
    if (s->lane >= 16 || s->lane < 0) {
        s->way = -s->way;
        s->lane += s->way;
    }
    yarn_spend(y, y->twist + 2);
    s->passes++;
    if ((s->passes & 31) == 31)
        s->snagged = 3;
    return bolt_push(b, (u16)(y->hue + (s->lane << 5)));
}

void weaver_start(struct Weaver *w, struct Motif *m)
{
    s32 i;

    w->motif = m;
    w->pc = m->code;
    w->depth = 0;
    w->loop = 0;
    w->cursor = 0;
    w->fault = 0;
    w->chosen = 0;
    for (i = 0; i < COUNT(Weaver, shuttles); i++) {
        w->shuttles[i].yarn = &gYarns[i];
        w->shuttles[i].way = 1;
        w->shuttles[i].lane = i * 3;
        w->shuttles[i].snagged = 0;
    }
}

/* One step of a weaver's program: 0 when it has ended. */
s32 weaver_step(struct Weaver *w, struct Mill *m)
{
    const struct Step *s = w->pc;
    struct Shuttle *sh = &w->shuttles[w->chosen];

    w->pc++;
    switch (s->op) {
    case OP_END:
        w->pc = w->motif->code;
        return 0;
    case OP_THROW:
        if (shuttle_throw(sh, m->out) < 0) {
            w->fault = 1;
            sh->yarn = yarn_fullest();
        }
        break;
    case OP_PICK:
        w->chosen = s->arg;
        if (w->chosen >= COUNT(Weaver, shuttles))
            w->chosen = 0;
        break;
    case OP_LIFT:
        heddle_lift(&m->heddles[(w->cursor + s->arg) & 7], s->count);
        break;
    case OP_LOOP:
        if (++w->loop < s->count)
            w->pc = s->jump;
        else
            w->loop = 0;
        break;
    case OP_CALL:
        if (w->depth < COUNT(Weaver, back)) {
            w->back[w->depth++] = w->pc;
            w->pc = s->jump;
        } else {
            w->fault = 2;
        }
        break;
    case OP_BACK:
        if (w->depth != 0)
            w->pc = w->back[--w->depth];
        break;
    case OP_SHIFT:
        w->cursor += s->arg;
        break;
    default:
        m->threads[w->chosen & 3][w->cursor & 7] = s->count;
        break;
    }
    return 1;
}

static void done_plain(struct Order *o, s32 got)
{
    gMill.till += o->pay * got / 100;
}

static void done_rush(struct Order *o, s32 got)
{
    if (got > 80)
        gFame += o->rush;
    else
        gFame--;
    gMill.till += o->pay;
}

/* Rush orders before the others, each kind by what it pays. */
void order_insert(struct Order **book, struct Order *o)
{
    while (*book != 0) {
        if (o->rush > (*book)->rush)
            break;
        if (o->rush == (*book)->rush && o->pay > (*book)->pay)
            break;
        book = &(*book)->later;
    }
    o->later = *book;
    *book = o;
}

void order_make(struct Order *o, u32 n)
{
    o->wanted = motif_find((n * 7) % NMOTIF * 11);
    o->yards = 20 + (n & 15);
    o->pay = 30 + (s16)((n * 5) & 63);
    o->rush = (n & 3) == 0 ? 1 + (n & 1) : 0;
    o->done = o->rush ? done_rush : done_plain;
    order_insert(&gMill.book, o);
}

s32 book_value(const struct Order *o)
{
    s32 sum = 0;

    for (; o != 0; o = o->later)
        sum += o->pay * (o->rush + 1);
    return sum;
}

void mill_finish(struct Mill *m)
{
    struct Bolt *b = m->out;
    struct Order *o = b->owner;

    if (o != 0) {
        o->done(o, b->grade);
        m->book = o->later;
        order_make(o, gTick);
    }
    b++;
    if (b >= gBolts + 3)
        b = gBolts;
    bolt_clear(b, m->book);
    m->out = b;
    if (m->book != 0 && m->book->wanted != 0)
        weaver_start(&m->weavers[0], m->book->wanted);
    m->shifts++;
}

void mill_run(struct Mill *m)
{
    s32 i;
    struct Weaver *w;

    for (i = 0; i < COUNT(Mill, weavers); i++) {
        w = &m->weavers[i];
        if (w->fault) {
            fault_log(i, w->fault);
            w->fault = 0;
            m->broken++;
            continue;
        }
        if (!weaver_step(w, m) && i == 0 && m->out->used >= m->book->yards)
            mill_finish(m);
    }
    if (m->out->used >= COUNT(Bolt, cells))
        mill_finish(m);
}

void bolt_draw(const struct Bolt *b, s32 y)
{
    s32 i;

    for (i = 0; i < b->used; i++)
        plot(i * 4, y, b->cells[i]);
    fill_rect(200, y, b->grade >> 3, 1, b->grade > 50 ? RGB(0, 31, 0) : RGB(31, 0, 0));
}

void weaver_draw(const struct Weaver *w, s32 x)
{
    s32 i;
    const struct Shuttle *s;

    for (i = 0; i < COUNT(Weaver, shuttles); i++) {
        s = &w->shuttles[i];
        fill_rect(x + s->lane * 3, 100 + i * 6, 5, 2, s->snagged ? RGB(31, 0, 0) : s->yarn->hue);
    }
    plot(x + w->cursor, 98, RGB(31, 31, 31));
}

u32 threads_sum(const struct Mill *m)
{
    u32 i, j, n = 0;

    for (i = 0; i < 4; i++)
        for (j = 0; j < 8; j++)
            n += m->threads[i][j];
    return n;
}

void code_fill(void)
{
    s32 i, j;
    struct Step *s;

    for (i = 0; i < NMOTIF; i++)
        for (j = 0; j < 8; j++) {
            s = &gCode[i][j];
            s->op = kScript[i][j];
            s->arg = (i + j) % 3 - 1;
            s->count = 2 + (i ^ j);
            s->jump = s->op == OP_CALL ? &gCode[2][0] : &gCode[i][0];
        }
}

void AgbMain(void)
{
    s32 i;

    VIDEO_MODE3_VBLANK_IRQ();
    code_fill();
    for (i = 0; i < NYARN; i++) {
        gYarns[i].hue = 40 * i + 9;
        gYarns[i].left = 120;
        gYarns[i].twist = i & 3;
    }
    for (i = 0; i < NMOTIF; i++)
        motif_add(&gMotifs[i], i * 11, gCode[i], 8 + i);
    for (i = 0; i < NORDER; i++)
        order_make(&gOrders[i], i);
    gMill.out = gBolts;
    bolt_clear(gBolts, gMill.book);
    for (i = 0; i < COUNT(Mill, weavers); i++)
        weaver_start(&gMill.weavers[i], &gMotifs[i]);
    for (;;) {
        VBlankIntrWait();
        mill_run(&gMill);
        bolt_draw(gMill.out, (s32)(gTick & 63));
        weaver_draw(&gMill.weavers[gTick & 1], 10);
        if (fault_recent(1, 600) > 3)
            yarn_fullest()->left += 50;
        fill_rect(0, 158, book_value(gMill.book) >> 4, 2, RGB(31, 31, 0));
        fill_rect(120, 158, heddles_ready(gMill.heddles, 8) & 63, 2, RGB(0, 31, 31));
        fill_rect(190, 158, threads_sum(&gMill) & 31, 2, RGB(31, 0, 31));
        gTick++;
    }
}
