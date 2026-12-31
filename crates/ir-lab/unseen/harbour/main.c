/* harbour: vessels queue for a port's berths, cranes unload them, pilots
 * are paid and a ring of ledger entries keeps the money. Invented for
 * docs/research/ir-unseen.md; its structs are drawn by layout.py. */
#include "gba.h"
#include "draw.h"
#include "layout.h"

#define NBERTH ((s32)(sizeof(((struct Port *)0)->berths) / sizeof(struct Berth)))
#define NCRANE ((s32)(sizeof(((struct Port *)0)->cranes) / sizeof(struct Crane)))
#define NLINE ((s32)(sizeof(((struct Berth *)0)->lines) / sizeof(s16)))
#define NVESSEL 9
#define NCARGO 40
#define NPILOT 5
#define NLEDGER 12

struct Port gPort;
struct Vessel gVessels[NVESSEL];
EWRAM struct Cargo gCargo[NCARGO];
struct Cargo *gSpareCargo;
struct Pilot gPilots[NPILOT];
struct Ledger gLedger[NLEDGER];
u8 gLedgerAt;
u32 gClock;
struct Tide gSea;
u32 gSeed;

static const s16 kSwell[8] = { 0, 3, 5, 3, 0, -3, -5, -3 };
static const u16 kKindTint[4] = { RGB(31, 8, 0), RGB(8, 31, 0), RGB(0, 8, 31), RGB(31, 31, 0) };

u32 chance(u32 below)
{
    gSeed = gSeed * 1103515245 + 12345;
    return ((gSeed >> 16) * below) >> 16;
}

void cargo_init(void)
{
    s32 i;

    gSpareCargo = 0;
    for (i = NCARGO - 1; i >= 0; i--) {
        gCargo[i].under = gSpareCargo;
        gSpareCargo = &gCargo[i];
    }
}

struct Cargo *cargo_take(u8 kind)
{
    struct Cargo *c = gSpareCargo;

    if (c == 0)
        return 0;
    gSpareCargo = c->under;
    c->under = 0;
    c->kind = kind;
    c->mass = 10 + chance(80);
    c->worth = (s16)(c->mass * 3 - 40);
    return c;
}

void cargo_drop(struct Cargo *c)
{
    c->under = gSpareCargo;
    gSpareCargo = c;
}

s32 stack_mass(const struct Cargo *c)
{
    s32 sum = 0;

    while (c != 0) {
        sum += c->mass;
        c = c->under;
    }
    return sum;
}

/* The heaviest of a stack, unlinked from it. */
struct Cargo *stack_heaviest(struct Cargo **top)
{
    struct Cargo **best = 0;
    u32 most = 0;
    struct Cargo *c;

    while (*top != 0) {
        if ((*top)->mass > most) {
            most = (*top)->mass;
            best = top;
        }
        top = &(*top)->under;
    }
    if (best == 0)
        return 0;
    c = *best;
    *best = c->under;
    c->under = 0;
    return c;
}

void tide_step(struct Tide *t, u32 clock)
{
    t->hour++;
    if (t->hour == 24)
        t->hour = 0;
    t->slope = kSwell[(clock >> 3) & 7];
    t->level += t->slope;
    if (t->level > 90)
        t->level = 90;
    else if (t->level < -90)
        t->level = -90;
}

void ledger_note(u8 cause, s32 net)
{
    struct Ledger *e = &gLedger[gLedgerAt];

    e->cause = cause;
    e->net = net;
    e->day = gClock >> 8;
    gLedgerAt++;
    if (gLedgerAt >= NLEDGER)
        gLedgerAt = 0;
    gPort.purse += net;
}

s32 ledger_total(u8 cause)
{
    s32 i, sum = 0;

    for (i = 0; i < NLEDGER; i++)
        if (gLedger[i].cause == cause)
            sum += gLedger[i].net;
    return sum;
}

static void steer_sail(struct Vessel *v, struct Tide *t)
{
    v->px += v->drift + (t->slope >> 1);
    if (v->px > 220) {
        v->px = 220;
        v->drift = -v->drift;
    } else if (v->px < 0) {
        v->px = 0;
        v->drift = -v->drift;
    }
}

static void steer_motor(struct Vessel *v, struct Tide *t)
{
    if (v->fuel == 0) {
        v->state = 3;
        return;
    }
    v->fuel--;
    v->px += v->drift * 2;
    v->py -= t->level > 0 ? 1 : 2;
    if (v->py < 0)
        v->py = 150;
}

struct Pilot *pilot_find(u8 least)
{
    struct Pilot *p;

    for (p = gPilots; p < gPilots + NPILOT; p++)
        if (p->aboard == 0 && p->rank >= least)
            return p;
    return 0;
}

void pilot_board(struct Pilot *p, struct Vessel *v)
{
    p->aboard = v;
    v->pilot = p;
    p->mood += 2;
}

void pilot_leave(struct Pilot *p, s32 wage)
{
    p->aboard->pilot = 0;
    p->aboard = 0;
    p->paid += wage;
    if (wage < 20)
        p->mood -= 5;
    ledger_note(2, -wage);
}

void vessel_launch(struct Vessel *v, u8 size)
{
    s32 n;
    struct Cargo *c;

    v->px = chance(200);
    v->py = 20 + chance(100);
    v->drift = (s8)chance(5) - 2;
    v->draught = size * 4;
    v->fuel = 60 + size * 10;
    v->state = 0;
    v->hold = 0;
    v->pilot = 0;
    v->astern = 0;
    v->steer = (size & 1) ? (void *)steer_motor : (void *)steer_sail;
    for (n = 0; n < size; n++) {
        c = cargo_take((u8)chance(4));
        if (c == 0)
            break;
        c->under = v->hold;
        v->hold = c;
    }
}

void port_enqueue(struct Port *p, struct Vessel *v)
{
    struct Vessel **end = &p->queue;

    while (*end != 0)
        end = &(*end)->astern;
    *end = v;
    v->astern = 0;
    v->state = 1;
    p->waiting++;
}

s32 berth_fits(const struct Berth *b, const struct Vessel *v)
{
    return b->moored == 0 && b->depth + b->local.level > v->draught;
}

void berth_moor(struct Berth *b, struct Vessel *v)
{
    s32 i;

    b->moored = v;
    v->state = 2;
    for (i = 0; i < NLINE; i++)
        b->lines[i] = v->draught * 2 + i;
    b->dues += 5;
}

void port_admit(struct Port *p)
{
    s32 i;
    struct Vessel *v = p->queue;
    struct Pilot *who;

    if (v == 0 || p->closed)
        return;
    for (i = 0; i < NBERTH; i++) {
        if (berth_fits(&p->berths[i], v)) {
            who = pilot_find(v->draught >> 3);
            if (who == 0)
                return;
            pilot_board(who, v);
            p->queue = v->astern;
            v->astern = 0;
            p->waiting--;
            berth_moor(&p->berths[i], v);
            return;
        }
    }
}

void crane_work(struct Crane *c)
{
    struct Vessel *v;
    u8 kind;

    if (c->busy != 0) {
        c->busy--;
        c->swing += 4;
        return;
    }
    if (c->hook != 0) {
        kind = c->hook->kind;
        c->lifted[kind & 3] += c->hook->mass;
        ledger_note(1, c->hook->worth);
        cargo_drop(c->hook);
        c->hook = 0;
        c->swing = 0;
        return;
    }
    if (c->at == 0)
        return;
    v = c->at->moored;
    if (v != 0 && v->hold != 0) {
        c->hook = stack_heaviest(&v->hold);
        c->busy = 1 + (c->hook->mass >> 3);
    }
}

void berth_strain(struct Berth *b)
{
    s32 i, worst = 0;

    for (i = 0; i < NLINE; i++) {
        b->lines[i] += b->local.slope;
        if (b->lines[i] > worst)
            worst = b->lines[i];
    }
    if (worst > 60)
        b->dues += worst - 60;
}

void berth_release(struct Port *p, struct Berth *b)
{
    struct Vessel *v = b->moored;

    if (v == 0 || v->hold != 0)
        return;
    ledger_note(3, b->dues);
    b->dues = 0;
    b->moored = 0;
    if (v->pilot != 0)
        pilot_leave(v->pilot, 15 + v->pilot->rank * 4);
    vessel_launch(v, (u8)(1 + chance(6)));
    if (p->waiting < 4)
        port_enqueue(p, v);
}

void vessel_draw(const struct Vessel *v)
{
    const struct Cargo *c;
    s32 y = v->py;

    for (c = v->hold; c != 0; c = c->under) {
        fill_rect(v->px, y, 6, 3, kKindTint[c->kind & 3]);
        y -= 3;
    }
    fill_rect(v->px - 2, v->py + 3, 10, 2, v->state == 3 ? RGB(31, 0, 0) : RGB(20, 20, 20));
}

void port_draw(const struct Port *p)
{
    s32 i;
    const struct Crane *c;

    for (i = 0; i < NBERTH; i++)
        fill_rect(i * 40, 150, p->berths[i].depth, 4,
                  p->berths[i].moored ? RGB(0, 31, 0) : RGB(6, 6, 6));
    for (i = 0; i < NCRANE; i++) {
        c = &p->cranes[i];
        fill_rect(100 + i * 20 + (c->swing & 15), 140, 3, 8, c->hook ? kKindTint[c->hook->kind & 3] : 0);
    }
}

void port_init(struct Port *p)
{
    s32 i, k;

    for (i = 0; i < NBERTH; i++) {
        p->berths[i].depth = 20 + i * 4;
        p->berths[i].moored = 0;
        p->berths[i].dues = 0;
        p->berths[i].local.level = i * 3;
        p->berths[i].local.hour = i;
    }
    for (i = 0; i < NCRANE; i++) {
        p->cranes[i].at = &p->berths[i * 2];
        p->cranes[i].hook = 0;
        p->cranes[i].busy = 0;
        for (k = 0; k < 4; k++)
            p->cranes[i].lifted[k] = 0;
    }
    p->queue = 0;
    p->waiting = 0;
    p->closed = 0;
    p->purse = 500;
}

/* The crane that has lifted most of one kind, or none. */
struct Crane *port_best_crane(struct Port *p, u32 kind)
{
    struct Crane *best = 0;
    u16 most = 0;
    s32 i;

    for (i = 0; i < NCRANE; i++)
        if (p->cranes[i].lifted[kind] > most) {
            most = p->cranes[i].lifted[kind];
            best = &p->cranes[i];
        }
    return best;
}

void crane_reassign(struct Port *p, struct Crane *c)
{
    s32 i;
    struct Berth *b;

    if (c->hook != 0 || (c->at != 0 && c->at->moored != 0))
        return;
    for (i = 0; i < NBERTH; i++) {
        b = &p->berths[i];
        if (b->moored != 0 && stack_mass(b->moored->hold) > 50) {
            c->at = b;
            return;
        }
    }
}

void frame(void)
{
    s32 i;
    struct Vessel *v;
    struct Crane *best;

    tide_step(&gSea, gClock);
    for (i = 0; i < NVESSEL; i++) {
        v = &gVessels[i];
        if (v->state == 0) {
            v->steer(v, &gSea);
            if (chance(100) < 2)
                port_enqueue(&gPort, v);
        }
        vessel_draw(v);
    }
    port_admit(&gPort);
    for (i = 0; i < NCRANE; i++) {
        crane_work(&gPort.cranes[i]);
        crane_reassign(&gPort, &gPort.cranes[i]);
    }
    for (i = 0; i < NBERTH; i++) {
        tide_step(&gPort.berths[i].local, gClock + i);
        berth_strain(&gPort.berths[i]);
        berth_release(&gPort, &gPort.berths[i]);
    }
    best = port_best_crane(&gPort, (gClock >> 6) & 3);
    if (best != 0)
        fill_rect(0, 0, best->lifted[0] & 127, 2, RGB(31, 31, 31));
    gPort.closed = gPort.purse < 0 || ledger_total(3) > 900;
    port_draw(&gPort);
    gClock++;
}

void AgbMain(void)
{
    s32 i;

    VIDEO_MODE3_VBLANK_IRQ();
    gSeed = 77;
    cargo_init();
    port_init(&gPort);
    for (i = 0; i < NPILOT; i++)
        gPilots[i].rank = i;
    for (i = 0; i < NVESSEL; i++)
        vessel_launch(&gVessels[i], (u8)(1 + (i & 3)));
    for (;;) {
        VBlankIntrWait();
        frame();
    }
}
