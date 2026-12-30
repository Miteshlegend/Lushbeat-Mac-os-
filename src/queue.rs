//! The order songs play in. A queue has `len` slots; with shuffle on, `order` holds every slot once
//! in a random order and `pos` is the place of the song that is playing.

fn mix(v: &mut [usize], rnd: &mut dyn FnMut() -> u32) {
    for i in (1..v.len()).rev() {
        v.swap(i, rnd() as usize % (i + 1));
    }
}

/// Keeps the shuffled order in step with the queue. Stepping through it changes nothing; picking a
/// song by hand starts a fresh order with that song first; songs added at the end are mixed in after
/// the ones already there.
pub fn sync(order: &mut Vec<usize>, pos: &mut usize, len: usize, cur: usize, rnd: &mut dyn FnMut() -> u32) {
    if order.len() == len && order.get(*pos) == Some(&cur) {
        return;
    }
    let old = order.len();
    if old > 0 && old < len && (order.get(*pos) == Some(&cur) || cur >= old) {
        let mut add: Vec<usize> = (old..len).filter(|&s| s != cur).collect();
        mix(&mut add, rnd);
        if cur >= old {
            order.push(cur);
            *pos = old;
        }
        order.extend(add);
        return;
    }
    let mut rest: Vec<usize> = (0..len).filter(|&s| s != cur).collect();
    mix(&mut rest, rnd);
    order.clear();
    order.push(cur);
    order.extend(rest);
    *pos = 0;
}

fn valid<'a>(order: Option<(&'a [usize], usize)>, len: usize, cur: usize) -> Option<(&'a [usize], usize)> {
    order.filter(|(o, p)| o.len() == len && o.get(*p) == Some(&cur))
}

/// The slot that plays after (`dir` 1) or before (`dir` -1) `cur`. `order` is the shuffled order and
/// the place in it, when shuffle is on. At the end of the queue: nothing when `stop_at_end`, else it
/// starts over.
pub fn step(order: Option<(&[usize], usize)>, len: usize, cur: usize, dir: i32, stop_at_end: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let v = valid(order, len, cur);
    let slot = |p: usize| v.map_or(p, |(o, _)| o[p]);
    let n = v.map_or(cur, |(_, p)| p) as i64 + dir as i64;
    if n >= 0 && (n as usize) < len {
        return Some(slot(n as usize));
    }
    if stop_at_end {
        return None;
    }
    Some(slot(if n < 0 { len - 1 } else { 0 }))
}

/// Every slot that is still to play after `cur`, in the order it will play.
pub fn upcoming(order: Option<(&[usize], usize)>, len: usize, cur: usize) -> Vec<usize> {
    match valid(order, len, cur) {
        Some((o, p)) => o[p + 1..].to_vec(),
        None => (cur + 1..len).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rnd() -> impl FnMut() -> u32 {
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 16) as u32
        }
    }

    #[test]
    fn shuffle_plays_every_song_once_before_any_repeats() {
        let (mut order, mut pos, mut r) = (Vec::new(), 0, rnd());
        sync(&mut order, &mut pos, 20, 7, &mut r);
        assert_eq!(order[0], 7, "the song that is playing stays");
        let mut played = vec![7];
        let mut cur = 7;
        while let Some(n) = step(Some((&order, pos)), 20, cur, 1, true) {
            pos += 1;
            cur = n;
            played.push(n);
        }
        let mut sorted = played.clone();
        sorted.sort();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>());
        assert_ne!(played, (0..20).map(|i| (i + 7) % 20).collect::<Vec<_>>(), "it is not just the list in order");
    }

    #[test]
    fn previous_goes_back_to_the_song_that_played_before() {
        let (mut order, mut pos, mut r) = (Vec::new(), 0, rnd());
        sync(&mut order, &mut pos, 10, 3, &mut r);
        let second = step(Some((&order, pos)), 10, 3, 1, true).unwrap();
        pos += 1;
        let third = step(Some((&order, pos)), 10, second, 1, true).unwrap();
        pos += 1;
        assert_eq!(step(Some((&order, pos)), 10, third, -1, false), Some(second));
    }

    #[test]
    fn the_queue_lists_what_step_will_play() {
        let (mut order, mut pos, mut r) = (Vec::new(), 0, rnd());
        sync(&mut order, &mut pos, 6, 2, &mut r);
        let list = upcoming(Some((&order, pos)), 6, 2);
        assert_eq!(list.len(), 5);
        assert_eq!(step(Some((&order, pos)), 6, 2, 1, true), Some(list[0]));
        // without shuffle it is simply the rest of the list
        assert_eq!(upcoming(None, 6, 2), vec![3, 4, 5]);
        assert_eq!(step(None, 6, 5, 1, true), None);
        assert_eq!(step(None, 6, 5, 1, false), Some(0));
    }

    #[test]
    fn picking_a_song_by_hand_reshuffles_and_new_songs_join_at_the_end() {
        let (mut order, mut pos, mut r) = (Vec::new(), 0, rnd());
        sync(&mut order, &mut pos, 8, 0, &mut r);
        let before = order.clone();
        // stepping keeps the order
        pos = 1;
        sync(&mut order, &mut pos, 8, before[1], &mut r);
        assert_eq!(order, before);
        // a song picked by hand becomes the first of a fresh order
        let pick = before[5];
        sync(&mut order, &mut pos, 8, pick, &mut r);
        assert_eq!((order[0], pos), (pick, 0));
        // four more songs arrive and the first of them starts playing: nothing already played comes back
        let had = order.clone();
        sync(&mut order, &mut pos, 12, 8, &mut r);
        assert_eq!(&order[..8], &had[..]);
        assert_eq!((order[8], pos), (8, 8));
        let mut tail = order[8..].to_vec();
        tail.sort();
        assert_eq!(tail, vec![8, 9, 10, 11]);
    }
}
