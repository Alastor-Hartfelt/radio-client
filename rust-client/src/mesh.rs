use crate::world::{World,AIR,BlockState};
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Face { pub position:[i32;3], pub direction:u8, pub state:BlockState }
const NORMALS:[[i32;3];6]=[[1,0,0],[-1,0,0],[0,1,0],[0,-1,0],[0,0,1],[0,0,-1]];
/// Initial opaque-block mesher. Transparent blocks require registry metadata.
pub fn mesh_section(world:&World,section:[i32;3])->Vec<Face>{
    let mut faces=Vec::new();
    let [sx,sy,sz]=section;
    let Some(ox)=sx.checked_mul(16) else {return faces};
    let Some(oy)=sy.checked_mul(16) else {return faces};
    let Some(oz)=sz.checked_mul(16) else {return faces};
    for y in 0..16 { for z in 0..16 { for x in 0..16 {
        let p=[ox+x,oy+y,oz+z];
        let state=world.block(p[0],p[1],p[2]);
        if state==AIR {continue}
        for (i,n) in NORMALS.iter().enumerate(){
            let neighbor=match (p[0].checked_add(n[0]),p[1].checked_add(n[1]),p[2].checked_add(n[2])){
                (Some(x),Some(y),Some(z))=>world.block(x,y,z), _=>AIR
            };
            if neighbor==AIR {faces.push(Face{position:p,direction:i as u8,state});}
        }
    }}}
    faces
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn culls_shared_faces(){
        let mut w=World::default();
        w.set_block(15,0,0,1);
        assert_eq!(mesh_section(&w,[0,0,0]).len(),6);
        w.set_block(16,0,0,1);
        assert_eq!(mesh_section(&w,[0,0,0]).len(),5);
        assert_eq!(mesh_section(&w,[1,0,0]).len(),5);
    }
}
