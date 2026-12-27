import React from "react";

export function Cloud() {
  return <svg aria-hidden="true" viewBox="0 0 48 36" width="38" height="30">
    <path d="M12 33a11 11 0 0 1-1-22 14 14 0 0 1 27 1 11 11 0 0 1-1 21Z" fill="#204ebb"/>
    <path d="M8 27h14l5-8h12M13 22h6l5-8h9" fill="none" stroke="#fff" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round"/>
  </svg>;
}

function Notebook() {
  return <g>
    <rect x="-57" y="-69" width="117" height="150" rx="6" fill="#23375e" opacity=".14"/>
    <rect x="-60" y="-71" width="116" height="149" rx="6" fill="#14284d"/>
    <rect x="-58" y="-75" width="111" height="149" rx="5" fill="#fff9e4" stroke="#203454" strokeWidth="2"/>
    <path d="M-53 70H50M-53 67H50" stroke="#c8c2af"/>
    <rect x="-60" y="-79" width="112" height="143" rx="5" fill="#2352be" stroke="#132c58" strokeWidth="2"/>
    <path d="M-52-77V63M-48-77V63" stroke="#132c58" opacity=".68"/>
    <path d="M-45-75H46V57" fill="none" stroke="#6290f9"/>
    <rect x="-36" y="-49" width="61" height="37" rx="2" fill="#fff9e4"/>
    <path d="M-27-39H7M-27-32H17M-27-25H17" stroke="#52628b" strokeWidth="1.4"/>
    <path d="M37-78V64" stroke="#162852" strokeWidth="5"/>
    <path d="M38-78V64" stroke="#274074"/>
    <path d="M10 73v15l5-4 5 4V73" fill="#ef764c" stroke="#b34729"/>
  </g>;
}

function Pen() {
  return <g stroke="#1d3454" strokeWidth="1.7" strokeLinejoin="round">
    <rect x="-4" y="-87" width="8" height="12" rx="2" fill="#354760"/>
    <rect x="-8" y="-78" width="16" height="125" rx="4" fill="#f5ede0"/>
    <path d="M-4-74v90" stroke="#c8c4b9" strokeWidth="3"/>
    <rect x="-9" y="-79" width="18" height="39" rx="3" fill="#ee7950"/>
    <path d="M4-73h10v40l-3 3" fill="none" strokeWidth="4" strokeLinecap="round"/>
    <path d="M-8 32H8V69L2 84H-2L-8 69Z" fill="#283d5c"/>
    <path d="M-4 37V66" stroke="#647b92" strokeWidth="2"/>
    <path d="M-7 69H7L2 84H-2Z" fill="#c6cdd3"/>
    <path d="M0 83V91" strokeWidth="3" strokeLinecap="round"/>
  </g>;
}

function Parcel() {
  return <g fill="#fff2d9" stroke="#283d5c" strokeLinejoin="round" strokeWidth="2">
    <path d="M-65-35 0-67 65-35V40L0 72-65 40Z"/>
    <path d="M-65-35 0-4 65-35 0-67Z" fill="#edb580"/>
    <path d="M0-4V72L65 40V-35Z" fill="#e69664"/>
    <path d="M-40-48 23-15V10L38 2V-23L-24-55Z" fill="white"/>
    <path d="M-50 8-19 23M-50 17-31 26"/>
  </g>;
}

// Illustrations belong to the two demo products. Unknown items get a parcel.
export function ProductArt({ code }) {
  return <svg aria-hidden="true" viewBox="-110 -110 220 220" className="product-art">
    {code === "NOTE-A5" ? <g transform="rotate(-13)"><Notebook /></g> :
      code === "PEN-05" ? <g transform="rotate(38) scale(1.15)"><Pen /></g> : <Parcel />}
  </svg>;
}

export function DeskArt() {
  return <svg aria-hidden="true" viewBox="0 0 420 284" className="desk-art">
    <g transform="translate(250 122) rotate(12)">
      <rect x="-83" y="-88" width="166" height="201" rx="5" fill="#325b91" opacity=".11"/>
      <rect x="-86" y="-93" width="166" height="201" rx="5" fill="#fffdf5" stroke="#53698d" strokeWidth="1.8"/>
      {Array.from({ length: 13 }, (_, i) => <path key={i} d={`M-75 ${-77+i*14}H70`} stroke="#cfdae7" />)}
      <path d="M-57-88V104" stroke="#f4afa2"/>
      <path d="M-12-66H46M-12-52H25M-12-38H37" stroke="#5972a1" strokeWidth="3" strokeLinecap="round"/>
    </g>
    <g transform="translate(166 148) rotate(-12) scale(1.42)"><Notebook /></g>
    <g transform="translate(308 155) rotate(34) scale(1.21)"><Pen /></g>
    <g stroke="#233c68" fill="none" strokeWidth="3" strokeLinecap="round">
      <path d="m78 60-14-8m22-3-5-15m-8 39-16 2"/>
      <path d="M347 228q-23 23-32 5t-8 0q-11 20-20 13t-9-9" stroke="#204ebb" strokeWidth="2"/>
    </g>
  </svg>;
}
