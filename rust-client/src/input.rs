#[derive(Default,Debug)]
pub struct Input {
    pub forward:bool, pub back:bool, pub left:bool, pub right:bool,
    pub jump:bool, pub sneak:bool, pub sprint:bool,
    mouse:[f64;2],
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
