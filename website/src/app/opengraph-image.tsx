import { ImageResponse } from 'next/og';
export const alt='Better Cartography — Geographic precision. Creative freedom.';
export const size={width:1200,height:630}; export const contentType='image/png';
export default function Image(){return new ImageResponse(<div style={{display:'flex',flexDirection:'column',justifyContent:'space-between',width:'100%',height:'100%',background:'#f4f0e6',color:'#253d40',padding:70}}><div style={{fontSize:28}}>BETTER CARTOGRAPHY · NATIVE FOR MAC</div><div style={{fontSize:88,lineHeight:1.05}}>Bring geography to life.</div><div style={{fontSize:30,color:'#287178'}}>Geographic precision. Creative freedom.</div></div>,size)}
