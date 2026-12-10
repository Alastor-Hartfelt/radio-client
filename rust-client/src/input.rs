/// Bounded pressed-key state for the opt-in local Play fixture. This is
/// keyboard intent only, not touch, body pose, crouching, or sprint physics.
#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Default)]
pub(crate) struct FixtureInputIntent(u16);

#[cfg(any(test, target_arch = "wasm32"))]
impl FixtureInputIntent {
    fn bit(code: &str) -> Option<u16> {
        Some(1 << match code {
            "KeyW" => 0,
            "KeyS" => 1,
            "KeyA" => 2,
            "KeyD" => 3,
            "Space" => 4,
            "ShiftLeft" => 5,
            "ShiftRight" => 6,
            "ControlLeft" => 7,
            "ControlRight" => 8,
            _ => return None,
        })
    }

    pub(crate) fn supports(code: &str) -> bool {
        Self::bit(code).is_some()
    }

    fn mask(&self) -> u8 {
        let basic = (self.0 & 0x1f) as u8;
        let sneak = if self.0 & ((1 << 5) | (1 << 6)) != 0 { 0x20 } else { 0 };
        let sprint = if self.0 & ((1 << 7) | (1 << 8)) != 0 { 0x40 } else { 0 };
        basic | sneak | sprint
    }

    pub(crate) fn set(&mut self, code: &str, pressed: bool) -> Option<u8> {
        let bit = Self::bit(code)?;
        let before = self.mask();
        if pressed { self.0 |= bit; } else { self.0 &= !bit; }
        let after = self.mask();
        (after != before).then_some(after)
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn sneak_held(&self) -> bool {
        self.mask() & crate::player_input_wire::SNEAK != 0
    }

    pub(crate) fn clear(&mut self) -> Option<u8> {
        let before = self.mask();
        self.0 = 0;
        (before != 0).then_some(0)
    }
}

#[cfg(test)]
#[test]
fn fixture_input_publishes_exact_changed_masks_with_paired_modifiers() {
    let mut state = FixtureInputIntent::default();
    assert!(!FixtureInputIntent::supports("KeyQ"));
    assert_eq!(state.set("KeyQ", true), None);
    assert_eq!(state.clear(), None);
    assert_eq!(state.set("KeyW", true), Some(1));
    assert_eq!(state.set("KeyW", true), None);
    assert_eq!(state.set("KeyS", true), Some(3)); // Opposing intentions, not velocity.
    assert_eq!(state.set("KeyA", true), Some(7));
    assert_eq!(state.set("KeyD", true), Some(15));
    assert_eq!(state.set("Space", true), Some(31));
    assert_eq!(state.set("ShiftLeft", true), Some(63));
    assert_eq!(state.set("ShiftRight", true), None);
    assert_eq!(state.set("ShiftLeft", false), None);
    assert_eq!(state.set("ControlRight", true), Some(127));
    assert_eq!(state.set("ControlLeft", true), None);
    assert_eq!(state.set("ControlRight", false), None);
    assert_eq!(state.set("ShiftRight", false), Some(95));
    assert_eq!(state.clear(), Some(0));
    assert_eq!(state.clear(), None);
    assert_eq!(state.set("ControlLeft", false), None);
    assert_eq!(state.set("KeyW", false), None);
}

#[derive(Default,Debug)]
pub struct Input {
    pub forward:bool, pub back:bool, pub left:bool, pub right:bool,
    pub jump:bool, pub sneak:bool, pub sprint:bool,
    mouse:[f64;2],
    #[cfg(any(test, target_arch = "wasm32"))]
    secure_directional_keys: u8,
}
impl Input {
    pub fn key(&mut self,code:&str,pressed:bool) {
        match code {
            "KeyW"=>self.forward=pressed,"KeyS"=>self.back=pressed,
            "KeyA"=>self.left=pressed,"KeyD"=>self.right=pressed,
            "Space"=>self.jump=pressed,"ShiftLeft"=>self.sneak=pressed,
            "ControlLeft"=>self.sprint=pressed,_=>{}
        }
    }
    /// Secure read-only browser navigation accepts physical aliases without
    /// letting the release of either binding cancel another held key.
    /// The caller has already required a trusted event and focused canvas.
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn secure_direction(&mut self, code: &str, pressed: bool, repeat: bool, plain: bool) -> bool {
        let bit = match code {
            "KeyW" => 0x01, "ArrowUp"    => 0x02,
            "KeyS" => 0x04, "ArrowDown"  => 0x08,
            "KeyA" => 0x10, "ArrowLeft"  => 0x20,
            "KeyD" => 0x40, "ArrowRight" => 0x80,
            _ => return false,
        };
        if pressed {
            if repeat || !plain { return false; }
            self.secure_directional_keys |= bit;
        } else {
            self.secure_directional_keys &= !bit;
        }
        self.forward = self.secure_directional_keys & 0x03 != 0;
        self.back    = self.secure_directional_keys & 0x0c != 0;
        self.left    = self.secure_directional_keys & 0x30 != 0;
        self.right   = self.secure_directional_keys & 0xc0 != 0;
        true
    }

    pub fn movement(&self)->[f32;2] {
        self.movement_with_touch([0.0;2])
    }
    /// Merge axis intents, not speeds: holding W and Forward is still one
    /// Forward press, and diagonals have the same maximum speed.
    pub fn movement_with_touch(&self, touch:[f32;2])->[f32;2] {
        let [side,forward]=touch.map(|axis|if axis.is_finite(){axis}else{0.0});
        let x=(self.right || side>0.0) as i32-(self.left || side<0.0) as i32;
        let z=(self.forward || forward>0.0) as i32-(self.back || forward<0.0) as i32;
        let length=((x*x+z*z) as f32).sqrt().max(1.0);
        [x as f32/length,z as f32/length]
    }
    pub fn mouse_delta(&mut self,x:f64,y:f64){
        if x.is_finite() && y.is_finite(){self.mouse[0]+=x;self.mouse[1]+=y;}
    }
    pub fn take_mouse(&mut self)->[f64;2]{std::mem::take(&mut self.mouse)}
    pub fn clear(&mut self){*self=Self::default();}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn soft_and_physical_controls_combine_without_double_speed() {
        let mut i=Input::default();
        i.key("KeyW",true);
        assert_eq!(i.movement_with_touch([0.0,1.0]),[0.0,1.0]);
        assert_eq!(i.movement_with_touch([0.0,-1.0]),[0.0,0.0]);
        let [x,z]=i.movement_with_touch([1.0,0.0]);
        assert!((x*x+z*z-1.0).abs()<0.00001);
        assert_eq!(i.movement_with_touch([f32::NAN,0.0]),[0.0,1.0]);
    }
    #[test]
    fn secure_direction_aliases_keep_independent_holds_and_retire_on_reset() {
        let mut i = Input::default();
        assert!(!i.secure_direction("ArrowUp", true, false, false));
        assert!(!i.secure_direction("ArrowUp", true, true, true));
        assert!(!i.secure_direction("Space", true, false, true));
        assert_eq!(i.movement(), [0.0, 0.0]);
        assert!(i.secure_direction("KeyW", true, false, true));
        assert!(i.secure_direction("ArrowUp", true, false, true));
        assert!(i.secure_direction("KeyW", false, false, false));
        assert_eq!(i.movement(), [0.0, 1.0]);
        assert!(i.secure_direction("ArrowDown", true, false, true));
        assert_eq!(i.movement(), [0.0, 0.0]);
        assert!(i.secure_direction("ArrowUp", false, false, false));
        assert_eq!(i.movement(), [0.0, -1.0]);
        i.clear();
        assert_eq!(i.movement(), [0.0, 0.0]);
        assert!(i.secure_direction("ArrowRight", true, false, true));
        assert_eq!(i.movement(), [1.0, 0.0]);
        assert!(i.secure_direction("KeyD", true, false, true));
        assert!(i.secure_direction("ArrowRight", false, false, true));
        assert_eq!(i.movement(), [1.0, 0.0]);
        i.clear();
        assert!(i.secure_direction("ArrowLeft", true, false, true));
        assert_eq!(i.movement(), [-1.0, 0.0]);
    }

    #[test] fn diagonal_and_focus_loss(){
        let mut i=Input::default();
        i.key("KeyW",true);i.key("KeyD",true);
        let [x,z]=i.movement();
        assert!((x*x+z*z-1.0).abs()<0.00001);
        i.mouse_delta(2.0,3.0);
        assert_eq!(i.take_mouse(),[2.0,3.0]);
        assert_eq!(i.take_mouse(),[0.0,0.0]);
        i.clear();assert_eq!(i.movement(),[0.0,0.0]);
    }
}
